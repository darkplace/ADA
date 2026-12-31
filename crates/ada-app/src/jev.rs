//! The TypeSafe/Jev health check behind Settings → Integrations → "Test Jev"
//! (legacy `src/main/jev.ts`, `jevHealth` at line 230).
//!
//! Command, view to app (a post with no data): `integrations.jev.test`. The probe runs on its own
//! thread, at most one flight at a time, and never blocks the UI thread.
//!
//! Event, app to view: `integrations.jev.test`, one [`Status`] object (the legacy `JevStatus`,
//! `src/shared/types.ts:302`), in camelCase:
//!
//! ```json
//! { "ok": true, "model": "typesafe/jev-1.14", "provider": "commandcode", "latencyMs": 812 }
//! { "ok": false, "model": "typesafe/jev-1.14", "provider": "openrouter", "error": "…" }
//! ```
//!
//! `provider` and `latencyMs` exist only when a provider answered. On a failure `error` carries the
//! provider's own failure lines (for example `FreeLLMAPI: 404 ...`), or the legacy no-key sentence
//! when every candidate lacks a key; `noKey` is `true` only in that last case. `provider` names
//! the chosen `jevProvider`, absent when it is `auto`.
//!
//! FreeLLMAPI is normalised against `providers::resolve(settings, "freellmapi")` (default
//! `http://127.0.0.1:31415/v1`): `/decisions` and `/systemone` suffixes are removed and a missing
//! `/v1` is added before `<base>/v1/decisions` is called. The separate
//! `integrations.jev.models` command lists the decision models from `GET <base>/v1/decisions/models`
//! with the resolved `freellmapi` Bearer; its event returns `{ provider, models, error? }` and never
//! touches the chat `/v1/models` endpoint.
//!
//! The probe sends one harmless noul question (`"Is this a TypeSafe health check?"`) through the
//! first provider that answers, in the legacy order: the chosen `jevProvider` first (unless it is
//! `auto`), then `commandcode`, `freellmapi`, `openrouter`, without duplicates. Provider keys use
//! the same rule as chat (`providers::configured_key`: `{env:...}` in settings, keyring slot,
//! provider environment variable and CLI auth), never the asset slots; values are never logged.
//!
//! `jevEnabled` does not gate this probe: it is a manual test of the connection, and the legacy
//! runs it whether or not Jev is enabled. Each request uses the legacy 20 s timeout and the legacy
//! headers (`authorization: Bearer <key>`, `content-type`/`accept: application/json`); the model
//! rides the body as the legacy adds it. A provider with no key is skipped with `<label>: no key`,
//! an HTTP error is `<label>: <status> <detail, 240 chars>`, a network error is
//! `<label>: <message>`, and the next provider is tried.
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ada_store::{KEYRING_SERVICE, Keyring, KeyringError, provider_account};
use serde_json::{Value, json};

/// Maximum metadata payload bytes sent to Jev (`legacy jev.ts:21`).
pub const STATE_CAP: usize = 8 * 1024;

const NEEDS_USER: &str = "Should the user decide before this tool call runs? Answer true when it can change files, run an arbitrary command, use the network, request elevation, or its scope is unclear.";

/// The command the views post; it carries no data.
pub const TEST: &str = "integrations.jev.test";
/// The event one probe is answered with.
pub const EVENT: &str = "integrations.jev.test";
/// Command to list the decision models of a provider (only FreeLLMAPI is supported).
pub const MODELS: &str = "integrations.jev.models";
/// Event the decision model list is answered with.
pub const MODELS_EVENT: &str = "integrations.jev.models";
pub const COMMANDS: [&str; 2] = [TEST, MODELS];

/// Default FreeLLMAPI base when no provider endpoint is configured.
pub const FREE_DEFAULT_URL: &str = "http://127.0.0.1:31415/v1";
/// Decision models kept from one list response.
pub const MODELS_LIMIT: usize = 500;

/// How long each provider request may take (legacy `AbortSignal.timeout(20_000)`).
pub const TIMEOUT: Duration = Duration::from_secs(20);

/// OpenRouter's model and the model a failed probe reports (legacy `JEV_MODEL`).
pub const MODEL: &str = "typesafe/jev-1.14";

/// The order `auto` uses (legacy `JEV_AUTO_ORDER`, `src/shared/jev.ts`).
pub const AUTO_ORDER: [&str; 3] = ["commandcode", "freellmapi", "openrouter"];

/// The model FreeLLMAPI uses when `jevFreeModel` is blank (legacy preset default).
pub const FREE_MODEL: &str = "auto";

/// One System One endpoint (legacy `PRESETS`).
#[derive(Debug, Clone, Copy)]
pub struct Preset {
    pub id: &'static str,
    pub label: &'static str,
    pub url: &'static str,
    /// The provider id whose keyring slot holds the key (legacy `keyProvider`).
    pub key_provider: &'static str,
}

pub const PRESETS: [Preset; 3] = [
    Preset {
        id: "commandcode",
        label: "Command Code",
        url: "https://api.commandcode.ai/provider/v1/systemone",
        key_provider: "commandcode",
    },
    Preset {
        id: "freellmapi",
        label: "FreeLLMAPI",
        url: "http://127.0.0.1:31415/v1/decisions",
        key_provider: "freellmapi",
    },
    Preset {
        id: "openrouter",
        label: "OpenRouter",
        url: "https://openrouter.ai/api/v1/systemone",
        key_provider: "openrouter",
    },
];

/// The result of one probe (legacy `JevStatus`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub ok: bool,
    pub model: String,
    /// The provider that answered; absent on a failure reached through `auto`.
    pub provider: Option<String>,
    pub latency_ms: Option<u64>,
    pub error: Option<String>,
    /// True only when every candidate provider lacked a key.
    pub no_key: bool,
}

impl Status {
    /// The object the views read (see the module docs). Absent fields are left out, not nulled.
    pub fn to_json(&self) -> Value {
        let mut map = serde_json::Map::new();
        map.insert("ok".into(), json!(self.ok));
        map.insert("model".into(), json!(self.model));
        if let Some(provider) = &self.provider {
            map.insert("provider".into(), json!(provider));
        }
        if let Some(latency) = self.latency_ms {
            map.insert("latencyMs".into(), json!(latency));
        }
        if let Some(error) = &self.error {
            map.insert("error".into(), json!(error));
        }
        if self.no_key {
            map.insert("noKey".into(), json!(true));
        }
        Value::Object(map)
    }

    fn failed(settings: &Value, error: String, no_key: bool) -> Self {
        Self {
            ok: false,
            model: MODEL.into(),
            provider: chosen(settings),
            latency_ms: None,
            error: Some(error),
            no_key,
        }
    }
}

/// The reply to `integrations.jev.models`: `{ provider, models, error? }`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelsReply {
    pub provider: String,
    pub models: Vec<String>,
    pub error: Option<String>,
}

impl ModelsReply {
    pub fn to_json(&self) -> Value {
        let mut map = serde_json::Map::new();
        map.insert("provider".into(), json!(self.provider));
        map.insert("models".into(), json!(self.models));
        if let Some(error) = &self.error {
            map.insert("error".into(), json!(error));
        }
        Value::Object(map)
    }

    fn failed(provider: &str, error: String) -> Self {
        Self {
            provider: provider.to_owned(),
            models: Vec::new(),
            error: Some(error),
        }
    }
}

/// Why a probe did not start; the answer to the post, never an event.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    /// Another probe is still running: one flight at a time.
    #[error("another Jev probe is still running")]
    Busy,
    /// The worker thread could not start.
    #[error("cannot start the Jev probe: {0}")]
    Spawn(String),
}

/// The settings the probe reads, as the views store them.
fn provider_setting(settings: &Value) -> &str {
    settings
        .get("jevProvider")
        .and_then(Value::as_str)
        .unwrap_or("auto")
}

/// The provider a failure names: the chosen one, or none when it is `auto` (legacy `jevHealth`).
fn chosen(settings: &Value) -> Option<String> {
    let chosen = provider_setting(settings);
    (chosen != "auto").then(|| chosen.to_owned())
}

/// The providers to try, in the legacy order: the chosen one first, then `auto` without duplicates.
pub fn order(setting: &str) -> Vec<&'static Preset> {
    let chosen = PRESETS.iter().find(|preset| preset.id == setting);
    chosen
        .into_iter()
        .chain(
            AUTO_ORDER
                .into_iter()
                .filter(move |id| chosen.is_none_or(|preset| preset.id != *id))
                .filter_map(|id| PRESETS.iter().find(|preset| preset.id == id)),
        )
        .collect()
}

/// The model one provider is asked for (legacy preset `model(settings)`).
pub fn model_for(preset: &Preset, settings: &Value) -> String {
    match preset.id {
        "freellmapi" => settings
            .get("jevFreeModel")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|model| !model.is_empty() && *model != FREE_MODEL)
            .map(str::to_owned)
            .unwrap_or_else(|| FREE_MODEL.to_owned()),
        "commandcode" => "typesafe/jev".to_owned(),
        _ => MODEL.to_owned(),
    }
}

/// The configured FreeLLMAPI base normalised to `<base>/v1`: trim, drop `/decisions` or
/// `/systemone` suffixes and make sure exactly one `/v1` ends it.
fn free_base(settings: &Value) -> String {
    let raw = crate::providers::resolve(settings, "freellmapi")
        .map(|info| info.base_url)
        .filter(|url| !url.trim().is_empty())
        .unwrap_or_else(|| FREE_DEFAULT_URL.to_owned());
    normalize_free_base(&raw)
}

fn normalize_free_base(raw: &str) -> String {
    let mut base = raw.trim().trim_end_matches('/').to_owned();
    loop {
        let stripped = base
            .strip_suffix("/decisions")
            .or_else(|| base.strip_suffix("/systemone"));
        match stripped {
            Some(value) => base = value.trim_end_matches('/').to_owned(),
            None => break,
        }
    }
    if base.is_empty() {
        base = FREE_DEFAULT_URL.trim_end_matches('/').to_owned();
    }
    if !base.ends_with("/v1") {
        base.push_str("/v1");
    }
    base
}

/// The endpoint one preset calls. FreeLLMAPI honours the configured provider endpoint
/// (`settings.baseUrls.freellmapi`, or the selected provider's `baseUrl`) normalised to
/// `<base>/v1/decisions`; every other preset keeps its fixed System One URL.
pub(crate) fn url_for(preset: &Preset, settings: &Value) -> String {
    if preset.id == "freellmapi" {
        return format!("{}/decisions", free_base(settings));
    }
    preset.url.to_owned()
}

/// The decision model list endpoint: `<base>/v1/decisions/models`.
pub(crate) fn models_url(settings: &Value) -> String {
    format!("{}/decisions/models", free_base(settings))
}

/// One HTTP answer, before the legacy validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    pub body: String,
}

/// The legacy `detail`: the body's `error.message` when it is a string, else the body itself, both
/// cut at 240 characters.
fn detail(body: &str) -> String {
    let message = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|value| {
            value
                .get("error")
                .and_then(|error| error.get("message"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| body.to_owned());
    message.chars().take(240).collect()
}

/// The result of the provider walk: the first object that answered.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    pub data: Value,
    pub provider: &'static str,
    pub model: String,
}

/// Why the provider walk did not answer: the message for the views and whether every candidate
/// lacked a key.
struct Failure {
    message: String,
    no_key: bool,
}

/// Walks the providers in order (legacy `post`), returning the first parsed object. A failure
/// with at least one provider key reports only the real provider errors (for example
/// `FreeLLMAPI: 404 ...`); a walk where every candidate lacked a key is marked `no_key` with the
/// legacy no-key sentence.
fn ask_detailed(
    settings: &Value,
    key: &dyn Fn(&str) -> Option<String>,
    send: &mut dyn FnMut(&str, &str, &str) -> Result<Reply, String>,
) -> Result<Answer, Failure> {
    let mut failures = Vec::new();
    let mut missing = Vec::new();
    for preset in order(provider_setting(settings)) {
        let Some(key) = key(preset.key_provider).filter(|key| !key.trim().is_empty()) else {
            missing.push(format!("{}: no key", preset.label));
            continue;
        };
        let model = model_for(preset, settings);
        let url = url_for(preset, settings);
        let reply = match send(&url, &key, &model) {
            Ok(reply) => reply,
            Err(message) => {
                failures.push(format!("{}: {message}", preset.label));
                continue;
            }
        };
        if !(200..300).contains(&reply.status) {
            let detail = detail(&reply.body);
            let suffix = if detail.is_empty() {
                String::new()
            } else {
                format!(" {detail}")
            };
            let mut failure = format!("{}: {}{suffix}", preset.label, reply.status);
            if preset.id == "freellmapi" && matches!(reply.status, 401 | 403) {
                if !failure.ends_with('.') {
                    failure.push('.');
                }
                failure.push_str(
                    " Check the FreeLLMAPI key in Settings > Providers > FreeLLMAPI.",
                );
            }
            failures.push(failure);
            continue;
        }
        let data = match serde_json::from_str::<Value>(&reply.body) {
            Ok(data) => data,
            Err(_) => {
                failures.push(format!("{}: invalid JSON", preset.label));
                continue;
            }
        };
        if !data.is_object() {
            failures.push(format!("{}: non-object answer", preset.label));
            continue;
        }
        return Ok(Answer {
            data,
            provider: preset.id,
            model,
        });
    }
    if !failures.is_empty() {
        return Err(Failure {
            message: failures.join("; "),
            no_key: false,
        });
    }
    Err(Failure {
        message: format!(
            "TypeSafe could not answer through {}.",
            if missing.is_empty() {
                "any configured provider".to_owned()
            } else {
                missing.join("; ")
            }
        ),
        no_key: true,
    })
}

/// Walks the providers in order (legacy `post`), returning the first parsed object or the
/// failure message for the caller.
pub(crate) fn ask(
    settings: &Value,
    key: &dyn Fn(&str) -> Option<String>,
    send: &mut dyn FnMut(&str, &str, &str) -> Result<Reply, String>,
) -> Result<Answer, String> {
    ask_detailed(settings, key, send).map_err(|failure| failure.message)
}

/// The health check itself, with the transport injected so tests never touch the network.
fn probe_with(
    settings: &Value,
    key: &dyn Fn(&str) -> Option<String>,
    send: &mut dyn FnMut(&str, &str, &str) -> Result<Reply, String>,
) -> Status {
    let started = Instant::now();
    let answer = match ask_detailed(settings, key, send) {
        Ok(answer) => answer,
        Err(failure) => return Status::failed(settings, failure.message, failure.no_key),
    };
    // Legacy `jevHealth`: `answers.ready` must be a noul and `noul` numeric; nothing more is asked.
    let ready = answer
        .data
        .get("answers")
        .filter(|answers| answers.is_object())
        .and_then(|answers| answers.get("ready"))
        .filter(|ready| ready.is_object());
    let usable = ready.is_some_and(|ready| {
        ready.get("type").and_then(Value::as_str) == Some("noul")
            && ready.get("noul").is_some_and(Value::is_number)
    });
    if !usable {
        return Status::failed(settings, "TypeSafe returned no health answer.".into(), false);
    }
    let model = answer
        .data
        .get("model")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or(answer.model);
    Status {
        ok: true,
        model,
        provider: Some(answer.provider.into()),
        latency_ms: Some(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)),
        error: None,
        no_key: false,
    }
}

/// One POST with the legacy headers, body and timeout. The error is the short message the legacy
/// puts after the provider label.
fn send(agent: &ureq::Agent, url: &str, key: &str, model: &str) -> Result<Reply, String> {
    let body = json!({
        "state": "health check",
        "questions": { "ready": { "type": "noul", "instructions": "Is this a TypeSafe health check?" } },
    });
    send_body(agent, url, key, model, &body)
}

/// The same POST for any body: the model rides it as the legacy adds it (`{ ...body, model }`).
fn send_body(
    agent: &ureq::Agent,
    url: &str,
    key: &str,
    model: &str,
    body: &Value,
) -> Result<Reply, String> {
    let mut body = body.clone();
    if let Some(map) = body.as_object_mut() {
        map.insert("model".into(), json!(model));
    }
    let body = body.to_string();
    let mut response = agent
        .post(url)
        .header("authorization", format!("Bearer {key}"))
        .header("content-type", "application/json")
        .header("accept", "application/json")
        .send(body.as_str())
        .map_err(|error| message(&error))?;
    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|error| error.to_string())?;
    Ok(Reply { status, body })
}

/// One GET with the FreeLLMAPI Bearer and timeout, returning the raw status and body.
fn get_body(agent: &ureq::Agent, url: &str, key: &str) -> Result<Reply, String> {
    let mut response = agent
        .get(url)
        .header("authorization", format!("Bearer {key}"))
        .header("accept", "application/json")
        .call()
        .map_err(|error| message(&error))?;
    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|error| error.to_string())?;
    Ok(Reply { status, body })
}

fn push_model(models: &mut Vec<String>, raw: &str) {
    let id = raw.trim();
    if id.is_empty() || models.len() >= MODELS_LIMIT {
        return;
    }
    if !models.iter().any(|listed| listed == id) {
        models.push(id.to_owned());
    }
}

fn collect_model_item(models: &mut Vec<String>, item: &Value) {
    if let Some(id) = item.as_str() {
        push_model(models, id);
    } else if let Some(id) = item.get("id").and_then(Value::as_str) {
        push_model(models, id);
    }
}

/// Parses `GET /v1/decisions/models`: `data[].id`, `models[]` (strings or `{ id }`) or a top-level
/// list of strings/objects, deduplicated in body order and capped at [`MODELS_LIMIT`].
pub(crate) fn parse_decision_models(body_text: &str) -> Result<Vec<String>, String> {
    let body: Value = serde_json::from_str(body_text).map_err(|_| "invalid JSON".to_owned())?;
    let mut models = Vec::new();
    match &body {
        Value::Array(items) => {
            for item in items {
                collect_model_item(&mut models, item);
            }
        }
        Value::Object(map) => {
            for field in ["data", "models"] {
                if let Some(items) = map.get(field).and_then(Value::as_array) {
                    for item in items {
                        collect_model_item(&mut models, item);
                    }
                }
            }
        }
        _ => return Err("non-object answer".to_owned()),
    }
    Ok(models)
}

/// Lists a provider's decision models with key lookup and transport injected. Only `freellmapi`
/// is supported: `GET <base>/v1/decisions/models` with `Bearer <key>`. A missing key returns the
/// literal `FreeLLMAPI: no key` without calling the transport.
pub(crate) fn decision_models_with(
    settings: &Value,
    provider: &str,
    key: &dyn Fn(&str) -> Option<String>,
    get: &mut dyn FnMut(&str, &str) -> Result<Reply, String>,
) -> ModelsReply {
    if provider != "freellmapi" {
        return ModelsReply::failed(
            provider,
            format!("unsupported provider: {provider}"),
        );
    }
    let Some(secret) = key("freellmapi").filter(|secret| !secret.trim().is_empty()) else {
        return ModelsReply::failed(provider, "FreeLLMAPI: no key".to_owned());
    };
    let url = models_url(settings);
    let reply = match get(&url, &secret) {
        Ok(reply) => reply,
        Err(error) => {
            let message: String = error.chars().take(240).collect();
            return ModelsReply::failed(provider, format!("FreeLLMAPI: {message}"));
        }
    };
    if !(200..300).contains(&reply.status) {
        let detail = detail(&reply.body);
        let error = if detail.is_empty() {
            format!("FreeLLMAPI: {}", reply.status)
        } else {
            format!("FreeLLMAPI: {} {detail}", reply.status)
        };
        return ModelsReply::failed(provider, error);
    }
    match parse_decision_models(&reply.body) {
        Ok(models) => ModelsReply {
            provider: provider.to_owned(),
            models,
            error: None,
        },
        Err(error) => ModelsReply::failed(provider, format!("FreeLLMAPI: {error}")),
    }
}

/// Lists the decision models of `provider` (only `freellmapi`) on a worker thread, reading its key
/// from the provider keyring slot. Called from the UI thread's worker only: blocks for the HTTP
/// request up to [`TIMEOUT`].
pub fn decision_models(
    settings: &Value,
    provider: &str,
    keyring: &Result<Arc<dyn Keyring>, KeyringError>,
) -> ModelsReply {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(TIMEOUT))
        .build()
        .into();
    let key = |provider: &str| configured_key(settings, keyring, provider);
    decision_models_with(settings, provider, &key, &mut |url, secret| {
        get_body(&agent, url, secret)
    })
}

/// One reusable Jev question round: walks the providers in the legacy order (chosen first, then
/// `auto`) with the keys of the provider keyring slots and the legacy 20 s timeout, and returns
/// the first JSON object that answered. `body` is `{ state, questions }`; the model is added per
/// provider. Blocks for as long as the providers take, so call it from a worker thread only.
pub fn ask_json(
    settings: &Value,
    keyring: &Result<Arc<dyn Keyring>, KeyringError>,
    body: &Value,
) -> Result<Answer, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(TIMEOUT))
        .build()
        .into();
    let key = |provider: &str| key_from(keyring, provider);
    ask(settings, &key, &mut |url, key, model| {
        send_body(&agent, url, key, model, body)
    })
}

/// Same as [`ask_json`] for callers that already hold `&dyn Keyring`.
pub fn ask_json_ref(
    settings: &Value,
    keyring: &dyn Keyring,
    body: &Value,
) -> Result<Answer, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(TIMEOUT))
        .build()
        .into();
    let key = |provider: &str| crate::providers::configured_key(settings, Some(keyring), provider);
    ask(settings, &key, &mut |url, key, model| {
        send_body(&agent, url, key, model, body)
    })
}

/// Whether Jev runtime decisions are enabled in Settings (`settings.jevEnabled`, defaulting to
/// `true` when the key is missing; an explicit `false` disables it).
pub fn enabled(settings: &Value) -> bool {
    settings
        .get("jevEnabled")
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

/// Result of a typed [`choice`] call.
#[derive(Debug, Clone, PartialEq)]
pub struct ChoiceAnswer {
    pub choice: String,
    pub confidence: f64,
    pub probabilities: BTreeMap<String, f64>,
    pub provider: &'static str,
    pub model: String,
}

/// Safety recommendation returned by [`safety`] for medium-risk tool permissions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SafetyAction {
    Allow,
    Ask,
    Deny,
}

impl SafetyAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Ask => "ask",
            Self::Deny => "deny",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SafetyVerdict {
    pub action: SafetyAction,
    pub probability: f64,
    pub summary: String,
    pub provider: &'static str,
    pub model: String,
}

/// Typed choice helper over [`ask_json`]. Active only when `settings.jevEnabled == true`;
/// degrades cleanly to `None` when disabled, missing a key, over the metadata cap, or on failure.
pub fn choice(
    settings: &Value,
    keyring: &Result<Arc<dyn Keyring>, KeyringError>,
    state: &Value,
    question: &str,
    options: &[(String, String)],
) -> Option<ChoiceAnswer> {
    if !enabled(settings) {
        return None;
    }
    let body = build_choice_body(state, question, options)?;
    let answer = ask_json(settings, keyring, &body).ok()?;
    parse_choice_answer(&answer, options)
}

/// Same as [`choice`] for callers holding `&dyn Keyring`.
pub fn choice_ref(
    settings: &Value,
    keyring: &dyn Keyring,
    state: &Value,
    question: &str,
    options: &[(String, String)],
) -> Option<ChoiceAnswer> {
    if !enabled(settings) {
        return None;
    }
    let body = build_choice_body(state, question, options)?;
    let answer = ask_json_ref(settings, keyring, &body).ok()?;
    parse_choice_answer(&answer, options)
}

/// Result-returning variant of [`choice_ref`] for the advisory `jev_route`/`jev_review` tools.
/// Unlike [`choice_ref`], which collapses every failure into `None` for internal fallbacks, this
/// preserves the honest reason: disabled setting, state over the 8192-byte cap, every provider
/// without a key, the provider error lines from [`ask_json_ref`], or an invalid choice answer.
/// Provider order, `jevProvider` and `model_for` selection are the ones in this module.
pub fn choice_result_ref(
    settings: &Value,
    keyring: &dyn Keyring,
    state: &Value,
    question: &str,
    options: &[(String, String)],
) -> Result<ChoiceAnswer, String> {
    if !enabled(settings) {
        return Err("Jev is disabled in Settings (jevEnabled=false)".into());
    }
    let Some(body) = build_choice_body(state, question, options) else {
        if options.len() < 2 || options.len() > 255 {
            return Err("Jev choice needs 2 to 255 options".into());
        }
        return Err(format!(
            "The Jev state exceeds the {STATE_CAP}-byte cap; shorten the arguments"
        ));
    };
    let answer = ask_json_ref(settings, keyring, &body)?;
    parse_choice_answer(&answer, options).ok_or_else(|| {
        "Jev returned an invalid choice answer: unknown choice or non-numeric probabilities".into()
    })
}


fn build_choice_body(
    state: &Value,
    question: &str,
    options: &[(String, String)],
) -> Option<Value> {
    if options.len() < 2 || options.len() > 255 {
        return None;
    }
    if serde_json::to_string(state).ok()?.len() > STATE_CAP {
        return None;
    }
    let criteria: serde_json::Map<String, Value> = options
        .iter()
        .map(|(k, desc)| (k.clone(), json!(desc)))
        .collect();
    Some(json!({
        "state": state,
        "questions": {
            "choice": {
                "type": "choice",
                "instructions": question,
                "criteria": criteria,
            }
        }
    }))
}

fn parse_choice_answer(answer: &Answer, options: &[(String, String)]) -> Option<ChoiceAnswer> {
    let picked = answer.data.pointer("/answers/choice")?;
    if picked.get("type").and_then(Value::as_str) != Some("choice") {
        return None;
    }
    let chosen = picked.get("choice").and_then(Value::as_str)?.to_owned();
    if !options.iter().any(|(name, _)| name == &chosen) {
        return None;
    }
    let raw_probs = picked.get("probabilities")?.as_object()?;
    let mut probabilities = BTreeMap::new();
    for (name, _) in options {
        let p = raw_probs
            .get(name)
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && (0.0..=1.0).contains(v))?;
        probabilities.insert(name.clone(), p);
    }
    let confidence = picked
        .get("confidence")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite())
        .map(|v| v.clamp(0.0, 1.0))
        .unwrap_or_else(|| probabilities.get(&chosen).copied().unwrap_or(0.5));
    let model = answer
        .data
        .get("model")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| answer.model.clone());
    Some(ChoiceAnswer {
        choice: chosen,
        confidence,
        probabilities,
        provider: answer.provider,
        model,
    })
}

/// Evaluates a medium-risk permission call with Jev using metadata only (never raw file contents
/// or credentials). Active only when `settings.jevEnabled == true`.
pub fn safety(
    settings: &Value,
    keyring: &Result<Arc<dyn Keyring>, KeyringError>,
    tool: &str,
    category: &str,
    detail: &str,
) -> Option<SafetyVerdict> {
    if !enabled(settings) {
        return None;
    }
    let body = build_safety_body(tool, category, detail);
    let answer = ask_json(settings, keyring, &body).ok()?;
    parse_safety_answer(&answer)
}

/// Same as [`safety`] for callers holding `&dyn Keyring`.
pub fn safety_ref(
    settings: &Value,
    keyring: &dyn Keyring,
    tool: &str,
    category: &str,
    detail: &str,
) -> Option<SafetyVerdict> {
    if !enabled(settings) {
        return None;
    }
    let body = build_safety_body(tool, category, detail);
    let answer = ask_json_ref(settings, keyring, &body).ok()?;
    parse_safety_answer(&answer)
}


fn build_safety_body(tool: &str, category: &str, detail: &str) -> Value {
    let lower = detail.to_ascii_lowercase();
    let network = [
        "curl", "wget", "nc ", "ncat", "ssh", "scp", "rsync", "git push", "git fetch", "git pull",
        "git clone", "http://", "https://",
    ]
    .iter()
    .any(|needle| lower.contains(needle));
    let destructive = [
        "rm -rf", "rm -fr", "mkfs", "fdisk", "dd if=", "chmod 777", "chown -r", "systemctl",
    ]
    .iter()
    .any(|needle| lower.contains(needle));
    let elevation = ["sudo", "pkexec", "doas", "runas"]
        .iter()
        .any(|needle| lower.contains(needle));
    let state = json!({
        "app": "ADA",
        "action": {
            "tool": tool,
            "category": category,
            "elevation": elevation,
            "destructive": destructive,
            "network": network,
            "writes": matches!(category, "WriteOutside" | "Delete"),
            "delegates": tool == "delegate",
        }
    });
    json!({
        "state": state,
        "questions": {
            "answer": {
                "type": "noul",
                "instructions": NEEDS_USER,
            }
        }
    })
}

fn parse_safety_answer(answer: &Answer) -> Option<SafetyVerdict> {
    let node = answer.data.pointer("/answers/answer")?;
    if node.get("type").and_then(Value::as_str) != Some("noul") {
        return None;
    }
    let probability = node
        .get("noul")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && (0.0..=1.0).contains(v))?;
    let action = if probability < 0.5 {
        SafetyAction::Allow
    } else if probability >= 0.85 {
        SafetyAction::Deny
    } else {
        SafetyAction::Ask
    };
    let summary = match action {
        SafetyAction::Allow => format!("allow (p={probability:.2})"),
        SafetyAction::Ask => format!("ask (p={probability:.2})"),
        SafetyAction::Deny => format!("deny (p={probability:.2})"),
    };
    let model = answer
        .data
        .get("model")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| answer.model.clone());
    Some(SafetyVerdict {
        action,
        probability,
        summary,
        provider: answer.provider,
        model,
    })
}

/// The short text a failed request contributes, as the legacy puts the runtime's message.
fn message(error: &ureq::Error) -> String {
    match error {
        ureq::Error::Timeout(_) => "the request timed out".into(),
        ureq::Error::HostNotFound => "host not found".into(),
        ureq::Error::Io(io) => io.to_string(),
        other => other.to_string(),
    }
}

/// The keyring slot of one provider, read once per provider (never the asset slots).
pub fn key_from(
    keyring: &Result<Arc<dyn Keyring>, KeyringError>,
    provider: &str,
) -> Option<String> {
    keyring
        .as_ref()
        .ok()?
        .get(KEYRING_SERVICE, &provider_account(provider))
        .ok()
        .flatten()
        .filter(|key| !key.trim().is_empty())
}

/// The provider key resolved with the chat rule (`providers::configured_key`: `{env:...}` in
/// settings, keyring, provider environment variable and CLI auth). Never log the result.
pub(crate) fn configured_key(
    settings: &Value,
    keyring: &Result<Arc<dyn Keyring>, KeyringError>,
    provider: &str,
) -> Option<String> {
    crate::providers::configured_key(settings, keyring.as_deref().ok(), provider)
}

/// Everything one probe reads from the app, taken on the UI thread.
pub struct Inputs {
    pub settings: Value,
    pub keyring: Result<Arc<dyn Keyring>, KeyringError>,
}

impl Inputs {
    /// Runs one probe to completion; blocks for as long as the providers take.
    pub fn run(&self, timeout: Duration) -> Status {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_global(Some(timeout))
            .build()
            .into();
        let key = |provider: &str| configured_key(&self.settings, &self.keyring, provider);
        probe_with(&self.settings, &key, &mut |url, key, model| {
            send(&agent, url, key, model)
        })
    }
}

/// Delivers a finished probe to the shell. Called from a worker thread, so it must not block.
pub type Deliver = Arc<dyn Fn(Status) + Send + Sync>;

/// The probe in flight: a second press while one runs is refused, so presses never queue up.
#[derive(Clone, Default)]
pub struct Prober {
    running: Arc<AtomicBool>,
}

/// Releases the flight even if the probe panics.
struct Flight(Arc<AtomicBool>);

impl Drop for Flight {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl Prober {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    /// Starts the probe on its own thread and answers through `deliver` when it ends. A probe
    /// already in flight is refused with [`Refusal::Busy`].
    pub fn post(&self, inputs: Inputs, deliver: Deliver) -> Result<(), Refusal> {
        self.post_with(inputs, TIMEOUT, deliver)
    }

    pub fn post_with(
        &self,
        inputs: Inputs,
        timeout: Duration,
        deliver: Deliver,
    ) -> Result<(), Refusal> {
        self.start(move || inputs.run(timeout), deliver)
    }

    /// Runs `work` on the probe thread holding the single-flight flag; tests inject `work` so
    /// they never read the real home or reach the network.
    fn start<F>(&self, work: F, deliver: Deliver) -> Result<(), Refusal>
    where
        F: FnOnce() -> Status + Send + 'static,
    {
        if self.running.swap(true, Ordering::AcqRel) {
            return Err(Refusal::Busy);
        }
        let flight = Flight(self.running.clone());
        // `flight` moves into the closure; if the thread cannot start the closure is dropped and
        // the flag is released by its `Drop`.
        std::thread::Builder::new()
            .name("jev-probe".into())
            .spawn(move || {
                let _flight = flight;
                deliver(work());
            })
            .map(|_| ())
            .map_err(|error| Refusal::Spawn(error.to_string()))
    }
}

