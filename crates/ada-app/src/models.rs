//! Runtime discovery of provider model ids and model metadata.
//!
//! Nothing here is a product catalog: model ids come from each provider's `GET <base>/models`
//! (when reachable) and context/effort metadata from the provider's own payload or the public
//! `models.dev/api.json` catalog. The merged result is cached in the data directory with a TTL;
//! a failed or empty live detection invalidates that provider's cached ids and metadata so a
//! stale cache never authorizes a missing, failed or changed endpoint. With no cache the fields
//! stay empty instead of falling back to stale hardcoded values.
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

use ada_store::Keyring;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::wave4::{cap, http, now_ms};

/// Cache file inside the app data directory.
pub const CACHE_FILE: &str = "models-cache.json";
/// Schema version of the model cache. Version 2 dropped the synthetic legacy effort lists;
/// version 3 adds per-model `free` and capability metadata; version 4 forces a full refetch so
/// caches created before the OpenCode/Command Code free catalogs pick them up; version 5 forces
/// a refetch so caches written while an invalid credential left a free-tier catalog empty (or
/// with paid models) are repopulated with the anonymous fallback; version 6 adds the detected
/// endpoint URL per provider so a stale cache cannot authorize a changed/missing endpoint;
/// version 8 drops id-based free inference: free/tier metadata comes only from the provider payload
/// (explicit `free`/`is_free` flag, zero cost) or `commandcode --list-models` FREE lines.
pub const CATALOG_VERSION: u32 = 8;
/// Public official catalog of model metadata (context and reasoning effort levels).
pub const CATALOG_URL: &str = "https://models.dev/api.json";
/// Public catalog of OpenCode Zen models (the chat endpoint is `inference/openai/v1`).
pub const OPENCODE_MODELS_URL: &str = "https://opencode.ai/zen/v1/models";
/// Upper bound for the optional `commandcode --list-models` probe.
const CLI_LIST_TIMEOUT: Duration = Duration::from_secs(4);
/// How long a cached catalog is considered current before the startup refresh runs again.
pub const CACHE_TTL_MS: i64 = 24 * 60 * 60 * 1000;

const ENDPOINT_TIMEOUT: Duration = Duration::from_secs(15);
const CATALOG_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_ENDPOINT_BYTES: u64 = 4 * 1024 * 1024;
const MAX_CATALOG_BYTES: u64 = 16 * 1024 * 1024;
const MAX_MODELS: usize = 500;
const MAX_CONTEXT_TOKENS: u64 = 100_000_000;

/// Per-model capabilities declared by a provider catalog. Absent fields mean the source did not
/// declare them (never invented).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCaps {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vision: Option<bool>,
}

impl ModelCaps {
    pub fn is_empty(&self) -> bool {
        self.tools.is_none() && self.reasoning.is_none() && self.vision.is_none()
    }
}

/// Per-model metadata from one source.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderModelData {
    #[serde(default)]
    pub models: Vec<String>,
    /// model id -> context window in tokens (only when the source declares it).
    #[serde(default)]
    pub contexts: BTreeMap<String, u64>,
    /// model id -> declared reasoning effort levels (only when the source declares them).
    #[serde(default)]
    pub efforts: BTreeMap<String, Vec<String>>,
    /// model id -> whether the provider catalog marks the model free (only when declared).
    #[serde(default)]
    pub free: BTreeMap<String, bool>,
    /// model id -> declared capabilities (only when declared).
    #[serde(default)]
    pub caps: BTreeMap<String, ModelCaps>,
}

/// Runtime model catalog: provider -> models, plus per-model context and effort metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCatalog {
    /// Cache schema version (current: [`CATALOG_VERSION`]). A missing version marks a legacy cache
    /// whose effort lists are untrusted and discarded on load.
    #[serde(default)]
    pub version: u32,
    /// When the last successful refresh completed (Unix milliseconds).
    #[serde(default)]
    pub fetched_at: Option<i64>,
    #[serde(default)]
    pub models: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub contexts: BTreeMap<String, BTreeMap<String, u64>>,
    #[serde(default)]
    pub efforts: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    #[serde(default)]
    pub free: BTreeMap<String, BTreeMap<String, bool>>,
    #[serde(default)]
    pub caps: BTreeMap<String, BTreeMap<String, ModelCaps>>,
    /// Provider id -> normalized base URL of the last successful live detection that produced
    /// `models`. An entry only authorizes availability for that same configured endpoint.
    #[serde(default)]
    pub endpoints: BTreeMap<String, String>,
}

impl Default for ModelCatalog {
    fn default() -> Self {
        Self {
            version: CATALOG_VERSION,
            fetched_at: None,
            models: BTreeMap::new(),
            contexts: BTreeMap::new(),
            efforts: BTreeMap::new(),
            free: BTreeMap::new(),
            caps: BTreeMap::new(),
            endpoints: BTreeMap::new(),
        }
    }
}

impl ModelCatalog {
    /// Loads the cache for a store's data directory, if it is open.
    pub fn for_store(store: &ada_store::Store) -> Self {
        store
            .data_dir()
            .map(|dir| Self::load(&dir))
            .unwrap_or_default()
    }

    /// Reads `<data dir>/models-cache.json`; a missing or malformed cache is an empty catalog.
    /// A cache from an older schema version is invalidated whole: its `fetched_at` is dropped
    /// (so `refresh_all(force=false)` refetches every catalog) and its derived data is cleared so
    /// obsolete models, free flags or capabilities are never served.
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join(CACHE_FILE);
        let Ok(text) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        let Ok(mut catalog) = serde_json::from_str::<Self>(&text) else {
            return Self::default();
        };
        if catalog.version < CATALOG_VERSION {
            catalog.fetched_at = None;
            catalog.models.clear();
            catalog.contexts.clear();
            catalog.efforts.clear();
            catalog.free.clear();
            catalog.caps.clear();
            catalog.endpoints.clear();
            catalog.version = CATALOG_VERSION;
        }
        catalog
    }

    /// Writes the cache atomically (temporary file in the same directory, then rename).
    pub fn save(&self, data_dir: &Path) -> Result<(), String> {
        std::fs::create_dir_all(data_dir)
            .map_err(|error| format!("cannot create the data directory: {error}"))?;
        let text = if self.version == CATALOG_VERSION {
            serde_json::to_string_pretty(self)
        } else {
            let mut current = self.clone();
            current.version = CATALOG_VERSION;
            serde_json::to_string_pretty(&current)
        }
        .map_err(|error| format!("cannot encode the model cache: {error}"))?;
        let path = data_dir.join(CACHE_FILE);
        let tmp = data_dir.join(format!("{CACHE_FILE}.tmp"));
        std::fs::write(&tmp, text)
            .map_err(|error| format!("cannot write the model cache: {error}"))?;
        std::fs::rename(&tmp, &path)
            .map_err(|error| format!("cannot replace the model cache: {error}"))
    }

    pub fn is_fresh(&self, now: i64) -> bool {
        self.fetched_at
            .is_some_and(|fetched| now.saturating_sub(fetched) < CACHE_TTL_MS)
    }

    pub fn models_for(&self, provider: &str) -> Vec<String> {
        self.models.get(provider).cloned().unwrap_or_default()
    }

    /// Deterministic first model the provider catalog marks free (`free == Some(true)`).
    /// Derived only from provider metadata (never from the model id/name/suffix); `None` when the
    /// catalog declares no free model for the provider.
    pub fn first_free_model(&self, provider: &str) -> Option<String> {
        let mut free: Vec<String> = self
            .models_for(provider)
            .into_iter()
            .filter(|model| {
                crate::models::model_is_free(provider, model, self.free_for(provider, model))
            })
            .collect();
        free.sort();
        free.into_iter().next()
    }

    /// Normalized endpoint URL of the last successful live detection for `provider`.
    pub fn endpoint_for(&self, provider: &str) -> Option<&str> {
        self.endpoints.get(provider).map(String::as_str)
    }

    /// Drops every cached detection fact of one provider (models and metadata), so an endpoint
    /// failure/empty answer or a configured-URL change never leaves stale ids authorizing it.
    pub(crate) fn clear_provider(&mut self, provider: &str) {
        self.models.remove(provider);
        self.contexts.remove(provider);
        self.efforts.remove(provider);
        self.free.remove(provider);
        self.caps.remove(provider);
        self.endpoints.remove(provider);
    }

    pub fn context_for(&self, provider: &str, model: &str) -> Option<u64> {
        self.contexts
            .get(provider)
            .and_then(|models| models.get(model))
            .copied()
    }

    pub fn efforts_for(&self, provider: &str, model: &str) -> Vec<String> {
        self.efforts
            .get(provider)
            .and_then(|models| models.get(model))
            .cloned()
            .unwrap_or_default()
    }

    pub fn free_for(&self, provider: &str, model: &str) -> Option<bool> {
        self.free
            .get(provider)
            .and_then(|models| models.get(model))
            .copied()
    }

    pub fn caps_for(&self, provider: &str, model: &str) -> Option<&ModelCaps> {
        self.caps.get(provider).and_then(|models| models.get(model))
    }

    /// Per-model efforts with the provider's user-declared list as fallback (custom providers).
    pub fn efforts_or_provider(
        &self,
        provider: &str,
        model: &str,
        provider_efforts: &[String],
    ) -> Vec<String> {
        let levels = self.efforts_for(provider, model);
        if levels.is_empty() {
            provider_efforts.to_vec()
        } else {
            levels
        }
    }

    /// The efforts a call may send: only levels declared by the endpoint or provider catalog, or
    /// the user-declared provider list for a custom provider. No invented fallback levels exist.
    pub fn declared_efforts(
        &self,
        provider: &str,
        model: &str,
        provider_efforts: &[String],
    ) -> Vec<String> {
        self.efforts_or_provider(provider, model, provider_efforts)
    }

    /// Provider ids whose models are refreshed: the built-in identity catalog plus the user's
    /// `customProviders` entries.
    pub fn scope(settings: &Map<String, Value>) -> Vec<String> {
        let mut ids: Vec<String> = ada_llm::catalog()
            .iter()
            .map(|preset| preset.id.to_owned())
            .collect();
        for id in crate::providers::custom_provider_ids(settings) {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        ids
    }
}

/// One provider refresh's result, already merged with the local cache.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderRefresh {
    pub provider: String,
    pub data: ProviderModelData,
    pub fetched_at: Option<i64>,
    pub error: Option<String>,
}

impl ProviderRefresh {
    /// Reply object for the `ada.provider.models` host event. `error` is absent on success.
    pub fn to_json(&self) -> Value {
        let mut map = Map::new();
        map.insert("provider".into(), Value::String(self.provider.clone()));
        map.insert("providerId".into(), Value::String(self.provider.clone()));
        map.insert(
            "models".into(),
            serde_json::to_value(&self.data.models).unwrap_or_else(|_| Value::Array(Vec::new())),
        );
        map.insert(
            "contexts".into(),
            serde_json::to_value(&self.data.contexts).unwrap_or_else(|_| Value::Object(Map::new())),
        );
        map.insert(
            "efforts".into(),
            serde_json::to_value(&self.data.efforts).unwrap_or_else(|_| Value::Object(Map::new())),
        );
        map.insert(
            "free".into(),
            serde_json::to_value(&self.data.free).unwrap_or_else(|_| Value::Object(Map::new())),
        );
        map.insert(
            "caps".into(),
            serde_json::to_value(&self.data.caps).unwrap_or_else(|_| Value::Object(Map::new())),
        );
        if let Some(fetched) = self.fetched_at {
            map.insert("fetchedAt".into(), Value::from(fetched));
        }
        if let Some(error) = &self.error {
            map.insert("error".into(), Value::String(error.clone()));
        }
        Value::Object(map)
    }
}

/// Parses one OpenAI-compatible `/models` body, keeping ids and any model metadata it carries.
pub fn parse_models_payload(body_text: &str) -> ProviderModelData {
    let Ok(body) = serde_json::from_str::<Value>(body_text) else {
        return ProviderModelData::default();
    };
    let mut data = ProviderModelData::default();
    if let Some(items) = body["data"].as_array() {
        for item in items {
            append_model(&mut data, item);
        }
    } else if let Some(items) = body["models"].as_array() {
        for item in items {
            append_model(&mut data, item);
        }
    }
    data
}

/// Extracts only the deduplicated model ids from a `/models` body, in body order.
pub fn parse_model_ids(body_text: &str) -> Vec<String> {
    parse_models_payload(body_text).models
}

fn append_model(data: &mut ProviderModelData, item: &Value) {
    // Only chat models belong in the picker; embedding/decision types are skipped.
    if let Some(kind) = item.get("type").and_then(Value::as_str) {
        if !kind.eq_ignore_ascii_case("chat") {
            return;
        }
    }
    let Some(raw) = item["id"]
        .as_str()
        .or_else(|| item["name"].as_str())
    else {
        return;
    };
    let id = raw.trim();
    if id.is_empty() || id.chars().count() > 200 || data.models.len() >= MAX_MODELS {
        return;
    }
    if data.models.iter().any(|listed| listed == id) {
        return;
    }
    data.models.push(id.to_owned());
    if let Some(context) = context_of(item) {
        data.contexts.insert(id.to_owned(), context);
    }
    let efforts = efforts_of(item);
    if !efforts.is_empty() {
        data.efforts.insert(id.to_owned(), efforts);
    }
    if let Some(free) = free_of(item) {
        data.free.insert(id.to_owned(), free);
    }
    if let Some(caps) = caps_of(item) {
        data.caps.insert(id.to_owned(), caps);
    }
}

/// Parses `models.dev/api.json` for the requested provider ids only.
pub fn parse_models_dev_catalog(
    body_text: &str,
    providers: &[String],
) -> BTreeMap<String, ProviderModelData> {
    let mut out = BTreeMap::new();
    let Ok(root) = serde_json::from_str::<Value>(body_text) else {
        return out;
    };
    let Some(root) = root.as_object() else {
        return out;
    };
    for provider in providers {
        let Some(entry) = root.get(provider).and_then(Value::as_object) else {
            continue;
        };
        let Some(models) = entry.get("models").and_then(Value::as_object) else {
            continue;
        };
        let mut data = ProviderModelData::default();
        for (model_id, model) in models {
            append_model_metadata(&mut data, model_id, model);
        }
        if !data.models.is_empty() {
            out.insert(provider.clone(), data);
        }
    }
    out
}

fn append_model_metadata(data: &mut ProviderModelData, model_id: &str, model: &Value) {
    let id = model_id.trim();
    if id.is_empty() || id.chars().count() > 200 || data.models.len() >= MAX_MODELS {
        return;
    }
    if data.models.iter().any(|listed| listed == id) {
        return;
    }
    data.models.push(id.to_owned());
    if let Some(context) = context_of(model) {
        data.contexts.insert(id.to_owned(), context);
    }
    let efforts = efforts_of(model);
    if !efforts.is_empty() {
        data.efforts.insert(id.to_owned(), efforts);
    }
    if let Some(free) = free_of(model) {
        data.free.insert(id.to_owned(), free);
    }
    if let Some(caps) = caps_of(model) {
        data.caps.insert(id.to_owned(), caps);
    }
}

/// Whether `model` is free for `provider`: only the provider catalog's explicit free metadata
/// (`Some(true)`) counts. A missing/`None` declaration or a suspicious id name/suffix never does;
/// free `opencode` models are CLI-routed-only and other providers keep their metadata rule.
pub(crate) fn model_is_free(provider: &str, model: &str, catalog_flag: Option<bool>) -> bool {
    let _ = (provider, model);
    catalog_flag == Some(true)
}

/// Whether a model is marked free by the provider payload: an explicit boolean `free`/`is_free`/
/// `isFree` field, or `cost` input/output/cache all zero. `None` means the payload declares neither;
/// the model id and its name/suffix are never inspected.
fn free_of(item: &Value) -> Option<bool> {
    for field in ["free", "is_free", "isFree"] {
        if let Some(flag) = item.get(field).and_then(Value::as_bool) {
            return Some(flag);
        }
    }
    let mut prices = Vec::new();
    for pointer in [
        "/cost/text/input/price",
        "/cost/text/output/price",
        "/cost/text/input/cache/read",
        "/cost/text/input/cache/write",
        "/cost/text/cache/read",
        "/cost/text/cache/write",
    ] {
        if let Some(price) = item.pointer(pointer).and_then(Value::as_f64) {
            prices.push(price);
        }
    }
    if prices.is_empty() {
        return None;
    }
    Some(prices.iter().all(|price| *price == 0.0))
}

/// Capabilities declared by the catalog: `capabilities.tools.supported`,
/// `capabilities.reasoning.supported`, and vision from `modalities.input` /
/// `input_modalities` containing `image`.
fn caps_of(item: &Value) -> Option<ModelCaps> {
    let tools = item
        .pointer("/capabilities/tools/supported")
        .and_then(Value::as_bool);
    let reasoning = item
        .pointer("/capabilities/reasoning/supported")
        .and_then(Value::as_bool);
    let mut vision = None;
    for pointer in [
        "/modalities/input",
        "/input_modalities",
        "/modalities/input_modalities",
    ] {
        if let Some(list) = item.pointer(pointer).and_then(Value::as_array) {
            vision = Some(
                list.iter()
                    .filter_map(Value::as_str)
                    .any(|kind| kind.eq_ignore_ascii_case("image")),
            );
            if vision == Some(true) {
                break;
            }
        }
    }
    let caps = ModelCaps {
        tools,
        reasoning,
        vision,
    };
    (!caps.is_empty()).then_some(caps)
}

fn context_of(value: &Value) -> Option<u64> {
    let candidates = [
        value.get("context_length"),
        value.get("context_window"),
        value.get("max_context_length"),
        value.get("context_limit"),
        value.get("max_context_tokens"),
        value.pointer("/limit/context"),
        value.pointer("/top_provider/context_length"),
        value.pointer("/context/length"),
    ];
    candidates.into_iter().flatten().find_map(token_count)
}

fn token_count(value: &Value) -> Option<u64> {
    let number = value
        .as_u64()
        .or_else(|| value.as_f64().filter(|n| n.is_finite() && *n >= 1.0).map(|n| n as u64))?;
    (number > 0 && number <= MAX_CONTEXT_TOKENS).then_some(number)
}

fn sanitize_effort(levels: &mut Vec<String>, raw: &str) {
    let level = raw.trim();
    if level.is_empty()
        || level.chars().count() > 32
        || !level
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-'))
    {
        return;
    }
    if !levels.iter().any(|listed: &String| listed == level) {
        levels.push(level.to_owned());
    }
}

fn push_effort_values(levels: &mut Vec<String>, value: Option<&Value>) {
    let Some(values) = value.and_then(Value::as_array) else {
        return;
    };
    for raw in values.iter().filter_map(Value::as_str) {
        sanitize_effort(levels, raw);
    }
}

fn push_effort_options(levels: &mut Vec<String>, value: Option<&Value>) {
    let Some(options) = value.and_then(Value::as_array) else {
        return;
    };
    for option in options {
        if option.get("type").and_then(Value::as_str) != Some("effort") {
            continue;
        }
        push_effort_values(levels, option.get("values"));
    }
}

/// Extracts the reasoning effort levels a model declares, from every known provider shape:
/// `reasoning.supported_efforts` (OpenRouter), `reasoning_options` entries of type `effort`,
/// `reasoning_efforts` and `efforts`, plus the same fields under `reasoning`/`capabilities`
/// containers (for example `capabilities.reasoning.supported_efforts`). `reasoning.default_effort`
/// is only a default, never an extra level. Values are trimmed, restricted to 32 ASCII
/// alphanumeric/`_`/`-` characters, deduplicated and kept in declaration order.
fn efforts_of(value: &Value) -> Vec<String> {
    let mut levels = Vec::new();
    let mut containers = vec![value];
    if let Some(reasoning) = value.get("reasoning") {
        containers.push(reasoning);
    }
    if let Some(capabilities) = value.get("capabilities") {
        containers.push(capabilities);
        if let Some(reasoning) = capabilities.get("reasoning") {
            containers.push(reasoning);
        }
    }
    for container in &containers {
        let field = container.get("supported_efforts");
        let field = field.or_else(|| container.get("supportedEfforts"));
        push_effort_values(&mut levels, field);
        push_effort_values(&mut levels, container.get("effort"));
    }
    for container in &containers {
        push_effort_options(&mut levels, container.get("reasoning_options"));
        push_effort_options(&mut levels, container.get("reasoningOptions"));
    }
    for container in &containers {
        push_effort_values(&mut levels, container.get("reasoning_efforts"));
        push_effort_values(&mut levels, container.get("reasoningEfforts"));
    }
    for container in &containers {
        push_effort_values(&mut levels, container.get("efforts"));
    }
    for container in &containers {
        if container.get("toggle").and_then(Value::as_bool) == Some(true) {
            sanitize_effort(&mut levels, "none");
        }
    }
    levels
}

/// Builds the actionable message for a rejected endpoint request, keeping the status code for
/// diagnostics and telling the person what to configure.
pub(crate) fn auth_error_message(provider: &str, status: u16) -> String {
    if provider == "local" {
        format!(
            "HTTP {status}: The local endpoint requires an API key. Enter the local endpoint API key and try again."
        )
    } else {
        format!(
            "HTTP {status}: Provider '{provider}' rejected the API key. Check or refresh its API key and try again."
        )
    }
}

/// The normalized OpenAI-compatible base URL for a provider endpoint. Local endpoints always get
/// exactly one `/v1` and must stay on localhost or a private LAN host.
fn normalized_endpoint_base(provider: &str, base_url: &str) -> Result<String, String> {
    if provider == "local" {
        let base = crate::local::r2::openai_base_url(base_url);
        if base.is_empty() {
            return Err(format!("No base URL configured for provider '{provider}'."));
        }
        if !crate::assets::is_local_endpoint(&base) {
            return Err(
                "The local model endpoint must be localhost or a private address.".into(),
            );
        }
        return Ok(base);
    }
    let base = crate::providers::normalize_base_url(base_url);
    if base.is_empty() {
        return Err(format!("No base URL configured for provider '{provider}'."));
    }
    Ok(base)
}

/// The models catalog URL of a provider: OpenCode Zen publishes its catalog on `/zen/v1/models`
/// while chat uses `/inference/openai/v1`; other providers use `<base>/models`.
pub(crate) fn provider_models_url(provider: &str, base_url: &str) -> Result<String, String> {
    let base = normalized_endpoint_base(provider, base_url)?;
    if provider == "opencode" && base == "https://opencode.ai/inference/openai/v1" {
        return Ok(OPENCODE_MODELS_URL.to_owned());
    }
    Ok(format!("{base}/models"))
}

/// Performs the catalog HTTP GET for `url`. `Authorization` is sent only when a key is given; no
/// placeholder key is invented.
fn request_catalog(url: &str, key: Option<&str>) -> Result<(u16, String), String> {
    let mut headers: Vec<(&str, String)> = Vec::new();
    if let Some(key) = key.map(str::trim).filter(|k| !k.is_empty()) {
        headers.push(("Authorization", format!("Bearer {key}")));
    }
    http(
        "GET",
        url,
        &headers,
        None,
        ENDPOINT_TIMEOUT,
        MAX_ENDPOINT_BYTES,
    )
    .map_err(|error| cap(&error, 240))
}

/// Fetches a provider catalog with the free-tier fallback: with a stored credential the request
/// carries `Authorization: Bearer <key>` and a 200 lists every model; for free-tier providers a
/// rejected credential (HTTP 401/403) retries without `Authorization` and keeps only free models.
/// Without a credential, free-tier providers query anonymously and keep only free models. Other
/// providers keep the previous behavior (401/403 is an error and no anonymous retry happens).
fn fetch_provider_catalog_with<R>(
    provider: &str,
    url: &str,
    key: Option<&str>,
    mut request: R,
) -> Result<ProviderModelData, String>
where
    R: FnMut(&str, Option<&str>) -> Result<(u16, String), String>,
{
    let free_tier = free_tier_provider(provider);
    let key = key.map(str::trim).filter(|k| !k.is_empty());
    if let Some(key) = key {
        match request(url, Some(key)) {
            Ok((status, text)) if (200..300).contains(&status) => {
                return Ok(parse_models_payload(&text));
            }
            Ok((status, _)) if free_tier && (status == 401 || status == 403) => {
                // A stale credential gets only free-catalog metadata from the public fallback.
                // This never authorizes chat: OpenCode free models are CLI-routed-only and the
                // snapshot decides what a provider/key/CLI route actually unlocks.
            }
            Ok((status, _)) if status == 401 || status == 403 => {
                return Err(auth_error_message(provider, status));
            }
            Ok((status, text)) => {
                return Err(format!("HTTP {status}: {}", cap(text.trim(), 240)));
            }
            Err(error) => return Err(cap(&error, 240)),
        }
    }
    match request(url, None) {
        Ok((status, text)) if (200..300).contains(&status) => {
            let data = parse_models_payload(&text);
            if free_tier {
                Ok(restrict_to_free(data))
            } else {
                Ok(data)
            }
        }
        Ok((status, _)) if status == 401 || status == 403 => {
            Err(auth_error_message(provider, status))
        }
        Ok((status, text)) => Err(format!("HTTP {status}: {}", cap(text.trim(), 240))),
        Err(error) => Err(cap(&error, 240)),
    }
}

/// Fetches `<base>/models` from the unified provider detector. `Authorization` is sent only when
/// a key is configured; no placeholder key is invented.
pub(crate) fn fetch_provider_endpoint_models(
    provider: &str,
    base_url: &str,
    key: Option<&str>,
) -> Result<ProviderModelData, String> {
    let url = provider_models_url(provider, base_url)?;
    fetch_provider_catalog_with(provider, &url, key, request_catalog)
}

fn fetch_models_dev(providers: &[String]) -> Result<BTreeMap<String, ProviderModelData>, String> {
    let headers = [
        ("User-Agent", "ADA/0.1".to_owned()),
        ("Accept", "application/json".to_owned()),
    ];
    match http(
        "GET",
        CATALOG_URL,
        &headers,
        None,
        CATALOG_TIMEOUT,
        MAX_CATALOG_BYTES,
    ) {
        Ok((status, text)) if (200..300).contains(&status) => {
            Ok(parse_models_dev_catalog(&text, providers))
        }
        Ok((status, text)) => Err(format!(
            "models.dev answered HTTP {status}: {}",
            cap(text.trim(), 160)
        )),
        Err(error) => Err(cap(&error, 200)),
    }
}

fn provider_credentials_with(
    settings: &Value,
    keyring: Option<&dyn Keyring>,
    provider: &str,
    sources: &crate::providers::KeySources,
) -> (String, bool, Option<String>) {
    let info = crate::providers::resolve(settings, provider);
    let base_url = info
        .as_ref()
        .map(|resolved| resolved.base_url.clone())
        .unwrap_or_default();
    let key_required = info.as_ref().is_some_and(|resolved| resolved.key_required);
    let account = info
        .as_ref()
        .map(|resolved| resolved.id.clone())
        .unwrap_or_else(|| provider.to_owned());
    let key = crate::providers::configured_key_with_sources(settings, keyring, &account, sources);
    (base_url, key_required, key)
}

fn free_tier_provider(provider: &str) -> bool {
    ada_llm::find(provider).is_some_and(|preset| preset.free_tier)
}

/// Drops paid models (and their metadata) from an endpoint payload when the caller has no
/// credential for a free-tier provider. Free models remain visible.
fn restrict_to_free(mut data: ProviderModelData) -> ProviderModelData {
    data.models
        .retain(|model| data.free.get(model).copied().unwrap_or(false));
    let keep: BTreeSet<String> = data.models.iter().cloned().collect();
    data.contexts.retain(|model, _| keep.contains(model));
    data.efforts.retain(|model, _| keep.contains(model));
    data.free.retain(|model, _| keep.contains(model));
    data.caps.retain(|model, _| keep.contains(model));
    data
}

fn apply_cli_free(mut data: ProviderModelData, free_ids: &BTreeSet<String>) -> ProviderModelData {
    for model in &data.models {
        if free_ids.contains(model) {
            data.free.insert(model.clone(), true);
        }
    }
    data
}

/// Parses `commandcode --list-models` lines: `<id>  FREE ...` marks that id as free.
pub fn parse_commandcode_list_models(text: &str) -> BTreeSet<String> {
    let mut free = BTreeSet::new();
    for line in text.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.is_empty() {
            continue;
        }
        let marked_free = tokens.iter().skip(1).any(|token| {
            token
                .trim_matches(|ch: char| matches!(ch, '(' | ')' | ',' | ';'))
                .eq_ignore_ascii_case("FREE")
        });
        let id = tokens[0];
        if marked_free && !id.is_empty() && id.chars().count() <= 200 {
            free.insert(id.to_owned());
        }
    }
    free
}

fn commandcode_cli_free_models_with_os<L, R>(
    provider: &str,
    os: crate::platform::dirs::TargetOs,
    mut lookup: L,
    run: R,
) -> BTreeSet<String>
where
    L: FnMut(&str) -> Option<String>,
    R: FnOnce(&str, &[&str], Duration) -> Result<(bool, String), String>,
{
    if provider != "commandcode" {
        return BTreeSet::new();
    }
    // Portable order: macOS/Linux `cmd`, `commandcode`, `command-code`; Windows
    // `commandcode`, `command-code`, `cmdc` (`cmd` is the shell there, not the CLI).
    let Some(bin) = crate::health::runtime_binary_lookup("commandcode", os, &mut lookup, None)
    else {
        return BTreeSet::new();
    };
    match run(&bin, &["--list-models"], CLI_LIST_TIMEOUT) {
        Ok((true, text)) => parse_commandcode_list_models(&text),
        _ => BTreeSet::new(),
    }
}


/// Optional CLI probe: never fails the refresh, never uses a shell, bounded timeout.
pub(crate) fn commandcode_cli_free_models(provider: &str) -> BTreeSet<String> {
    commandcode_cli_free_models_with_os(
        provider,
        crate::platform::dirs::TargetOs::current(),
        |name| crate::platform::which::which(name).map(|path| path.display().to_string()),
        crate::wave4::run_capture,
    )
}

/// What a provider refresh may call, decided before touching the network.
#[derive(Debug, Clone, PartialEq, Eq)]
enum EndpointPlan {
    Ready {
        base_url: String,
        key: Option<String>,
    },
    Unavailable(String),
}

fn configured_local_endpoint(settings: &Value) -> Option<String> {
    settings
        .get("localEndpoint")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|endpoint| !endpoint.is_empty())
        .map(str::to_owned)
}


fn endpoint_plan_with(
    settings: &Value,
    keyring: Option<&dyn Keyring>,
    provider: &str,
    base_url_override: Option<&str>,
    sources: &crate::providers::KeySources,
) -> EndpointPlan {
    let (resolved_base, key_required, key) =
        provider_credentials_with(settings, keyring, provider, sources);
    let override_base = base_url_override
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .map(str::to_owned);
    if provider == "local" {
        let base = override_base.or_else(|| {
            configured_local_endpoint(settings).map(|_| resolved_base.clone())
        });
        let Some(base) = base else {
            return EndpointPlan::Unavailable(format!(
                "No base URL configured for provider '{provider}'."
            ));
        };
        match normalized_endpoint_base("local", &base) {
            Ok(base_url) => EndpointPlan::Ready { base_url, key },
            Err(error) => EndpointPlan::Unavailable(error),
        }
    } else {
        if key_required && key.is_none() && !free_tier_provider(provider) {
            return EndpointPlan::Unavailable(format!(
                "No API key stored for provider '{provider}'."
            ));
        }
        let base = override_base.unwrap_or(resolved_base);
        match normalized_endpoint_base(provider, &base) {
            Ok(base_url) => EndpointPlan::Ready { base_url, key },
            Err(error) => EndpointPlan::Unavailable(error),
        }
    }
}

/// `models.dev` may only enrich ids returned by a built-in cloud endpoint; it never supplies
/// model ids for the local engine, the FreeLLMAPI local proxy, or user-defined providers.
fn metadata_eligible(provider: &str) -> bool {
    ada_llm::find(provider)
        .is_some_and(|preset| !matches!(preset.id, "local" | "freellmapi" | "custom"))
}

/// Merges one provider's sources over the catalog, keeping cached metadata for models the live
/// endpoint still lists. A failed or empty endpoint clears every cached fact of the provider.
/// `metadata` only enriches ids the endpoint returned; its `models` list never supplies ids.
fn merge_provider(
    catalog: &mut ModelCatalog,
    provider: &str,
    endpoint: Option<Result<ProviderModelData, String>>,
    metadata: Option<&ProviderModelData>,
    metadata_error: Option<&str>,
) -> (ProviderModelData, bool, Option<String>) {
    let existing_models = catalog.models_for(provider);
    let existing_contexts = catalog
        .contexts
        .get(provider)
        .cloned()
        .unwrap_or_default();
    let existing_efforts = catalog.efforts.get(provider).cloned().unwrap_or_default();
    let existing_free = catalog.free.get(provider).cloned().unwrap_or_default();
    let existing_caps = catalog.caps.get(provider).cloned().unwrap_or_default();

    let endpoint_error = match &endpoint {
        Some(Err(error)) => Some(error.clone()),
        _ => None,
    };
    let endpoint_ok = matches!(&endpoint, Some(Ok(_)));
    let endpoint_data = match endpoint {
        Some(Ok(data)) => Some(data),
        _ => None,
    };
    // Metadata is never a source of model ids: it may only enrich ids an endpoint returned, and
    // only for providers eligible for the public metadata catalog (never local/custom proxies).
    let metadata_source = if endpoint_ok && metadata_eligible(provider) {
        metadata
    } else {
        None
    };

    // A failed or empty live endpoint never keeps ids from the previous cache: local/custom
    // endpoints and cloud catalogs must be re-detected instead of authorizing stale models.
    let models = endpoint_data
        .as_ref()
        .map(|data| data.models.clone())
        .unwrap_or_default();
    let live = endpoint_ok;
    if !live || models.is_empty() {
        catalog.clear_provider(provider);
        let error = if live {
            None
        } else if let Some(error) = endpoint_error {
            Some(error)
        } else if let Some(error) = metadata_error {
            Some(error.to_owned())
        } else {
            Some(format!("No model source available for provider '{provider}'."))
        };
        return (ProviderModelData::default(), live, error);
    }

    let mut contexts = BTreeMap::new();
    let mut efforts = BTreeMap::new();
    let mut free = BTreeMap::new();
    let mut caps = BTreeMap::new();
    for model in &models {
        let context = endpoint_data
            .as_ref()
            .and_then(|data| data.contexts.get(model).copied())
            .or_else(|| metadata_source.and_then(|meta| meta.contexts.get(model).copied()))
            .or_else(|| existing_contexts.get(model).copied());
        if let Some(context) = context {
            contexts.insert(model.clone(), context);
        }
        let levels = endpoint_data
            .as_ref()
            .and_then(|data| data.efforts.get(model).cloned())
            .filter(|levels| !levels.is_empty())
            .or_else(|| {
                metadata_source
                    .and_then(|meta| meta.efforts.get(model).cloned())
                    .filter(|levels| !levels.is_empty())
            });
        if let Some(levels) = levels {
            efforts.insert(model.clone(), levels);
        }
        let is_free = endpoint_data
            .as_ref()
            .and_then(|data| data.free.get(model).copied())
            .or_else(|| metadata_source.and_then(|meta| meta.free.get(model).copied()));
        if let Some(is_free) = is_free {
            free.insert(model.clone(), is_free);
        }
        let model_caps = endpoint_data
            .as_ref()
            .and_then(|data| data.caps.get(model).cloned())
            .or_else(|| metadata_source.and_then(|meta| meta.caps.get(model).cloned()))
            .filter(|caps| !caps.is_empty());
        if let Some(model_caps) = model_caps {
            caps.insert(model.clone(), model_caps);
        }
    }

    let changed = models != existing_models
        || contexts != existing_contexts
        || efforts != existing_efforts
        || free != existing_free
        || caps != existing_caps;
    if changed || !models.is_empty() || endpoint_ok {
        if models.is_empty() {
            catalog.models.remove(provider);
        } else {
            catalog.models.insert(provider.to_owned(), models.clone());
        }
        if contexts.is_empty() {
            catalog.contexts.remove(provider);
        } else {
            catalog.contexts.insert(provider.to_owned(), contexts.clone());
        }
        if efforts.is_empty() {
            catalog.efforts.remove(provider);
        } else {
            catalog.efforts.insert(provider.to_owned(), efforts.clone());
        }
        if free.is_empty() {
            catalog.free.remove(provider);
        } else {
            catalog.free.insert(provider.to_owned(), free.clone());
        }
        if caps.is_empty() {
            catalog.caps.remove(provider);
        } else {
            catalog.caps.insert(provider.to_owned(), caps.clone());
        }
    }

    (
        ProviderModelData {
            models,
            contexts,
            efforts,
            free,
            caps,
        },
        live,
        None,
    )
}

fn fetch_metadata_for(
    provider: &str,
    endpoint_has_models: bool,
) -> (Option<ProviderModelData>, Option<String>) {
    if !endpoint_has_models || !metadata_eligible(provider) {
        return (None, None);
    }
    let scope = vec![provider.to_owned()];
    match fetch_models_dev(&scope) {
        Ok(map) => (map.get(provider).cloned(), None),
        Err(error) => (None, Some(error)),
    }
}

/// Refreshes one provider from its endpoint and the public metadata catalog, updates the cache and
/// returns what the views' `ada.provider.models` event carries.
pub fn refresh_provider(
    settings: &Value,
    keyring: Option<&dyn Keyring>,
    data_dir: &Path,
    provider: &str,
    base_url_override: Option<&str>,
) -> ProviderRefresh {
    refresh_provider_core(
        settings,
        keyring,
        data_dir,
        provider,
        base_url_override,
        &crate::providers::KeySources::live(),
        fetch_provider_endpoint_models,
        fetch_metadata_for,
        commandcode_cli_free_models,
    )
}

fn refresh_provider_core<F, M, C>(
    settings: &Value,
    keyring: Option<&dyn Keyring>,
    data_dir: &Path,
    provider: &str,
    base_url_override: Option<&str>,
    sources: &crate::providers::KeySources,
    fetch: F,
    metadata_for: M,
    cli_free: C,
) -> ProviderRefresh
where
    F: Fn(&str, &str, Option<&str>) -> Result<ProviderModelData, String>,
    M: Fn(&str, bool) -> (Option<ProviderModelData>, Option<String>),
    C: Fn(&str) -> BTreeSet<String>,
{
    let now = now_ms();
    let mut catalog = ModelCatalog::load(data_dir);
    let original = catalog.clone();
    let provider = provider.trim().to_owned();
    let plan = match endpoint_plan_with(settings, keyring, &provider, base_url_override, sources) {
        EndpointPlan::Ready { base_url, key } => (base_url, key),
        EndpointPlan::Unavailable(error) => {
            if catalog.endpoints.contains_key(&provider)
                || catalog.models.contains_key(&provider)
                || catalog.contexts.contains_key(&provider)
                || catalog.efforts.contains_key(&provider)
                || catalog.free.contains_key(&provider)
                || catalog.caps.contains_key(&provider)
            {
                catalog.clear_provider(&provider);
                if let Err(save_error) = catalog.save(data_dir) {
                    eprintln!("ADA: model cache: {save_error}");
                }
            }
            return ProviderRefresh {
                provider,
                data: ProviderModelData::default(),
                fetched_at: catalog.fetched_at,
                error: Some(error),
            };
        }
    };
    let (base_url, key) = plan;
    let has_key = key.is_some();
    let endpoint_result = fetch(&provider, &base_url, key.as_deref()).map(|mut data| {
        let free_ids = cli_free(&provider);
        if !free_ids.is_empty() {
            data = apply_cli_free(data, &free_ids);
        }
        if free_tier_provider(&provider) && !has_key {
            data = restrict_to_free(data);
        }
        data
    });
    let endpoint_has_models = endpoint_result
        .as_ref()
        .is_ok_and(|data| !data.models.is_empty());
    let (metadata, metadata_error) = metadata_for(&provider, endpoint_has_models);
    let (data, live, error) = merge_provider(
        &mut catalog,
        &provider,
        Some(endpoint_result),
        metadata.as_ref(),
        metadata_error.as_deref(),
    );
    if live && !data.models.is_empty() {
        catalog.endpoints.insert(provider.clone(), base_url);
    } else {
        catalog.endpoints.remove(&provider);
    }
    if live {
        catalog.fetched_at = Some(now);
    }
    if live || catalog != original {
        if let Err(save_error) = catalog.save(data_dir) {
            eprintln!("ADA: model cache: {save_error}");
        }
    }
    ProviderRefresh {
        provider,
        data,
        fetched_at: catalog.fetched_at,
        error: if live { None } else { error },
    }
}

/// Refreshes every scoped provider in the background at startup (or on demand with `force`).
/// A fresh cache is reused unless `force` is set. Returns the catalog now stored in the cache.
pub fn refresh_all(
    settings: &Value,
    keyring: Option<&dyn Keyring>,
    data_dir: &Path,
    force: bool,
) -> ModelCatalog {
    refresh_all_core(
        settings,
        keyring,
        data_dir,
        force,
        &crate::providers::KeySources::live(),
        fetch_provider_endpoint_models,
        |providers| fetch_models_dev(providers),
        commandcode_cli_free_models,
    )
}

fn refresh_all_core<F, M, C>(
    settings: &Value,
    keyring: Option<&dyn Keyring>,
    data_dir: &Path,
    force: bool,
    sources: &crate::providers::KeySources,
    fetch: F,
    metadata_batch: M,
    cli_free: C,
) -> ModelCatalog
where
    F: Fn(&str, &str, Option<&str>) -> Result<ProviderModelData, String>,
    M: Fn(&[String]) -> Result<BTreeMap<String, ProviderModelData>, String>,
    C: Fn(&str) -> BTreeSet<String>,
{
    let now = now_ms();
    let mut catalog = ModelCatalog::load(data_dir);
    let scope = match settings.as_object() {
        Some(doc) => ModelCatalog::scope(doc),
        None => ada_llm::catalog()
            .iter()
            .map(|preset| preset.id.to_owned())
            .collect(),
    };
    if !force && catalog.is_fresh(now) {
        return catalog;
    }
    let mut plans: Vec<(String, String, Option<String>)> = Vec::new();
    for provider in &scope {
        if let EndpointPlan::Ready { base_url, key } =
            endpoint_plan_with(settings, keyring, provider, None, sources)
        {
            plans.push((provider.clone(), base_url, key));
        }
    }
    let eligible: BTreeSet<String> =
        plans.iter().map(|(provider, _, _)| provider.clone()).collect();
    let original = catalog.clone();
    // Providers that cannot be called now (missing key, no endpoint) lose their stale cache so it
    // is never served as if the endpoint had answered.
    catalog.models.retain(|provider, _| eligible.contains(provider));
    catalog.contexts.retain(|provider, _| eligible.contains(provider));
    catalog.efforts.retain(|provider, _| eligible.contains(provider));
    catalog.free.retain(|provider, _| eligible.contains(provider));
    catalog.caps.retain(|provider, _| eligible.contains(provider));
    catalog.endpoints.retain(|provider, _| eligible.contains(provider));
    let endpoints: Vec<(String, String, Result<ProviderModelData, String>)> = plans
        .iter()
        .map(|(provider, base_url, key)| {
            let result = fetch(provider, base_url, key.as_deref()).map(|mut data| {
                let free_ids = cli_free(provider);
                if !free_ids.is_empty() {
                    data = apply_cli_free(data, &free_ids);
                }
                if free_tier_provider(provider) && key.is_none() {
                    data = restrict_to_free(data);
                }
                data
            });
            (provider.clone(), base_url.clone(), result)
        })
        .collect();
    let metadata_scope: Vec<String> = endpoints
        .iter()
        .filter(|(provider, _, result)| {
            result
                .as_ref()
                .is_ok_and(|data| !data.models.is_empty())
                && metadata_eligible(provider)
        })
        .map(|(provider, _, _)| provider.clone())
        .collect();
    let metadata_result: Result<BTreeMap<String, ProviderModelData>, String> =
        if metadata_scope.is_empty() {
            Ok(BTreeMap::new())
        } else {
            metadata_batch(&metadata_scope)
        };
    let metadata_error = metadata_result.as_ref().err().cloned();
    let metadata = metadata_result.as_ref().ok();
    let mut live_any = false;
    for (provider, base_url, endpoint) in endpoints {
        let meta = metadata.and_then(|map| map.get(&provider));
        let (data, live, _) = merge_provider(
            &mut catalog,
            &provider,
            Some(endpoint),
            meta,
            metadata_error.as_deref(),
        );
        if live && !data.models.is_empty() {
            catalog.endpoints.insert(provider, base_url);
        } else {
            catalog.endpoints.remove(&provider);
        }
        live_any |= live;
    }
    if live_any {
        catalog.fetched_at = Some(now);
    }
    if catalog != original {
        if let Err(error) = catalog.save(data_dir) {
            eprintln!("ADA: model cache: {error}");
        }
    }
    catalog
}

