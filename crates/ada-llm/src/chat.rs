//! Blocking OpenAI-compatible SSE. Call from a worker, never a UI thread.
use std::{
    fmt,
    io::{BufRead, BufReader, Read},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{RecvTimeoutError, sync_channel},
    },
    time::Duration,
};

pub use ada_domain::{ToolCall, ToolFunction};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    #[serde(rename = "type")]
    pub kind: String,
    pub function: FunctionSpec,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FunctionSpec {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Clone)]
pub struct ChatRequest {
    /// API root, including `/v1` when the provider requires it.
    pub base_url: String,
    pub api_key: Option<String>,
    pub model: String,
    pub messages: Vec<ChatMessage>,
    pub temperature: Option<f64>,
    /// The reasoning effort the provider declares support for (legacy
    /// `modelKwargs.reasoning_effort`, `freechain.ts:404`); absent sends none.
    pub effort: Option<String>,
    /// Optional provider-specific session header `(name, value)` (for example
    /// `("x-opencode-session", task_id)` for OpenCode Go).
    pub session_header: Option<(String, String)>,
    pub tools: Vec<ToolSpec>,
}

// Omit all user-controlled fields: a caller may accidentally copy a credential into any of them.
impl fmt::Debug for ChatRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChatRequest").finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ChatEvent {
    Delta {
        text: String,
    },
    ReasoningDelta {
        text: String,
    },
    Usage {
        input_tokens: u64,
        output_tokens: u64,
        cache_hit_tokens: u64,
        cache_miss_tokens: u64,
        cost_usd: Option<f64>,
    },
    ToolCalls(Vec<ToolCall>),
    Done,
    Error(ChatError),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ChatError {
    #[error("Chat cancelled")]
    Cancelled,
    #[error("Invalid chat endpoint, model or temperature")]
    InvalidRequest,
    #[error("Provider HTTP {status}: {body}")]
    Http { status: u16, body: String },
    #[error("Provider error: {0}")]
    Provider(String),
    #[error("Could not connect to or read from the chat provider")]
    Network,
    #[error("Malformed chat stream: {0}")]
    Malformed(&'static str),
    #[error("Provider stream ended before [DONE]")]
    UnexpectedEof,
}

/// Emits deltas and optional cumulative usage, then exactly one Done or Error. The return value
/// agrees with that terminal event. No retries or redirects (a POST must never be replayed).
///
/// Cancellation is polled every 25ms, including while awaiting HTTP headers/body. The private I/O
/// worker may remain in a blocking read until the 300s per-chunk read deadline; there is no
/// overall cap. It stops on cancellation or receiver disconnect and never emits further
/// callbacks. A turn ends on `[DONE]`, user cancellation or read inactivity. No async runtime.
pub fn stream_chat(
    request: ChatRequest,
    cancel: Arc<AtomicBool>,
    mut on_event: impl FnMut(ChatEvent),
) -> Result<(), ChatError> {
    let secret = request.api_key.clone().filter(|key| !key.is_empty());
    let mut pending = String::new();
    let mut pending_reasoning = String::new();
    let result = stream_inner(request, cancel, &mut |event| match event {
        ChatEvent::Delta { text } => {
            if let Some(text) = redact_delta(&mut pending, text, secret.as_deref()) {
                on_event(ChatEvent::Delta { text });
            }
        }
        ChatEvent::ReasoningDelta { text } => {
            if let Some(text) = redact_delta(&mut pending_reasoning, text, secret.as_deref()) {
                on_event(ChatEvent::ReasoningDelta { text });
            }
        }
        ChatEvent::ToolCalls(mut calls) => {
            for call in &mut calls {
                call.id = redact(&call.id, secret.as_deref());
                call.function.name = redact(&call.function.name, secret.as_deref());
                call.function.arguments = redact(&call.function.arguments, secret.as_deref());
            }
            on_event(ChatEvent::ToolCalls(calls));
        }
        other => on_event(other),
    });
    if !pending.is_empty() {
        on_event(ChatEvent::Delta { text: pending });
    }
    if !pending_reasoning.is_empty() {
        on_event(ChatEvent::ReasoningDelta {
            text: pending_reasoning,
        });
    }
    match &result {
        Ok(()) => on_event(ChatEvent::Done),
        Err(error) => on_event(ChatEvent::Error(error.clone())),
    }
    result
}

/// Whether a chat base URL is allowed: `https` for any valid host; `http` only for loopback or
/// private/local hosts (same policy as `localEndpoint`: IPv4 127/8, 10/8, 172.16/12, 192.168/16;
/// IPv6 loopback; `localhost` or `.local` domains). Credentials, query and fragment are refused.
fn valid_chat_base_url(url: &url::Url) -> bool {
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return false;
    }
    let Some(host) = url.host() else {
        return false;
    };
    if url.scheme() == "https" {
        return true;
    }
    match host {
        url::Host::Domain(domain) => {
            let domain = domain.to_ascii_lowercase();
            domain == "localhost" || domain.ends_with(".local")
        }
        url::Host::Ipv4(ip) => {
            let octets = ip.octets();
            octets[0] == 127
                || octets[0] == 10
                || (octets[0] == 192 && octets[1] == 168)
                || (octets[0] == 172 && (16..=31).contains(&octets[1]))
        }
        url::Host::Ipv6(ip) => ip.is_loopback(),
    }
}

fn stream_inner(
    request: ChatRequest,
    cancel: Arc<AtomicBool>,
    on_event: &mut impl FnMut(ChatEvent),
) -> Result<(), ChatError> {
    if cancel.load(Ordering::Acquire) {
        return Err(ChatError::Cancelled);
    }
    let url = url::Url::parse(&request.base_url).map_err(|_| ChatError::InvalidRequest)?;
    if !valid_chat_base_url(&url)
        || request.model.trim().is_empty()
        || request.temperature.is_some_and(|t| !t.is_finite())
        || request.effort.as_ref().is_some_and(|effort| {
            effort.is_empty() || effort.contains(['\r', '\n']) || effort.len() > 32
        })
        || request.api_key.as_ref().is_some_and(|key| {
            key.is_empty() || key.contains(['\r', '\n']) || request.base_url.contains(key)
        })
    {
        return Err(ChatError::InvalidRequest);
    }
    let (tx, rx) = sync_channel(1);
    let worker_cancel = cancel.clone();
    std::thread::Builder::new()
        .name("ada-chat-http".into())
        .spawn(move || {
            let result = http_stream(request, &worker_cancel, |event| {
                if worker_cancel.load(Ordering::Acquire) {
                    return Err(ChatError::Cancelled);
                }
                tx.send(Ok(event)).map_err(|_| ChatError::Cancelled)
            });
            let _ = tx.send(result.map(|()| ChatEvent::Done));
        })
        .map_err(|_| ChatError::Network)?;
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(ChatError::Cancelled);
        }
        match rx.recv_timeout(Duration::from_millis(25)) {
            Ok(Ok(ChatEvent::Done)) => {
                return if cancel.load(Ordering::Acquire) {
                    Err(ChatError::Cancelled)
                } else {
                    Ok(())
                };
            }
            Ok(Ok(event)) => {
                if cancel.load(Ordering::Acquire) {
                    return Err(ChatError::Cancelled);
                }
                on_event(event);
            }
            Ok(Err(error)) => return Err(error),
            Err(RecvTimeoutError::Timeout) => (),
            Err(RecvTimeoutError::Disconnected) => return Err(ChatError::Network),
        }
    }
}

/// Whether a provider routes to Anthropic (which carries signature-bound thinking blocks and
/// `cache_control` breakpoints, ported from `provider-context.ts`). Design decision: provider
/// identity (`anthropic`) is the only signal; there is no Anthropic family metadata in the
/// provider catalog, and model ids are never pattern-matched. Anthropic-family models routed
/// through another provider (e.g. OpenRouter) remain an accepted unknown until a paid route is
/// verified.
pub fn is_anthropic_target(provider: &str, model: &str) -> bool {
    let _ = model;
    provider.eq_ignore_ascii_case("anthropic")
}

const ANTHROPIC_KEYS: &[&str] = &["cache_control", "thinking", "signature"];
const PRIVATE_KEYS: &[&str] = &[
    "cache_control",
    "thinking",
    "signature",
    "reasoning",
    "reasoning_content",
    "reasoning_details",
    "provider_specific_fields",
];
const PRIVATE_BLOCKS: &[&str] = &["thinking", "redacted_thinking", "reasoning"];

fn clean_block(block: &Value, anthropic: bool) -> Option<Value> {
    let Some(obj) = block.as_object() else {
        return Some(block.clone());
    };
    if let Some(kind) = obj.get("type").and_then(Value::as_str)
        && PRIVATE_BLOCKS.contains(&kind)
        && !anthropic
    {
        return None;
    }
    let mut out = obj.clone();
    if anthropic {
        for key in PRIVATE_KEYS {
            if !ANTHROPIC_KEYS.contains(key) {
                out.remove(*key);
            }
        }
    } else {
        for key in PRIVATE_KEYS {
            out.remove(*key);
        }
    }
    Some(Value::Object(out))
}

fn strip_inline_thinking_tags(text: &str) -> String {
    let mut current = text.to_owned();
    for (open, close) in [("<think>", "</think>"), ("<thinking>", "</thinking>")] {
        loop {
            let lower = current.to_ascii_lowercase();
            let Some(start) = lower.find(open) else {
                break;
            };
            let end = lower[start..]
                .find(close)
                .map(|rel| start + rel + close.len())
                .unwrap_or(current.len());
            current.replace_range(start..end, "");
        }
    }
    current.trim().to_owned()
}

/// Normalizes a raw JSON message object for a target provider/model (stripping incompatible
/// reasoning/thinking blocks and provider-private keys without mutating the source).
pub fn normalize_json_message_for_target(message: &Value, provider: &str, model: &str) -> Value {
    let anthropic = is_anthropic_target(provider, model);
    let Some(obj) = message.as_object() else {
        return message.clone();
    };
    let mut out = obj.clone();
    if let Some(content) = out.get("content").cloned() {
        let cleaned = match content {
            Value::Array(blocks) => Value::Array(
                blocks
                    .iter()
                    .filter_map(|b| clean_block(b, anthropic))
                    .collect(),
            ),
            Value::String(s) if !anthropic => Value::String(strip_inline_thinking_tags(&s)),
            other => other,
        };
        out.insert("content".into(), cleaned);
    }
    if anthropic {
        for key in PRIVATE_KEYS {
            if !ANTHROPIC_KEYS.contains(key) {
                out.remove(*key);
            }
        }
    } else {
        for key in PRIVATE_KEYS {
            out.remove(*key);
        }
    }
    Value::Object(out)
}

/// Produces a normalized copy of a conversation thread safe to send to `(provider, model)` when
/// switching providers or models mid-task (`legacy-local/beta:src/main/orchestrator/provider-context.ts`).
pub fn normalize_thread_for_target(
    messages: &[ChatMessage],
    provider: &str,
    model: &str,
) -> Vec<ChatMessage> {
    let anthropic = is_anthropic_target(provider, model);
    messages
        .iter()
        .map(|msg| {
            let mut copy = msg.clone();
            let trimmed = copy.content.trim_start();
            if trimmed.starts_with('[')
                && let Ok(Value::Array(blocks)) = serde_json::from_str::<Value>(trimmed)
                && blocks.iter().all(Value::is_object)
            {
                let kept: Vec<Value> = blocks
                    .iter()
                    .filter_map(|b| clean_block(b, anthropic))
                    .collect();
                if let Ok(serialized) = serde_json::to_string(&kept) {
                    copy.content = serialized;
                }
            } else if !anthropic
                && (copy.content.contains("<think>") || copy.content.contains("<thinking>"))
            {
                copy.content = strip_inline_thinking_tags(&copy.content);
            }
            copy
        })
        .collect()
}

/// Every non-auth extra HTTP header sent with `request`: the provider-declared session header
/// (e.g. `x-opencode-session` for OpenCode Go), when the request carries one.
pub fn request_headers(request: &ChatRequest) -> Result<Vec<(String, String)>, ChatError> {
    let mut headers: Vec<(String, String)> = Vec::new();
    if let Some((name, value)) = &request.session_header {
        let name = name.trim();
        let value = value.trim();
        if name.is_empty()
            || value.is_empty()
            || name.len() > 256
            || value.len() > 256
            || name.contains(['\r', '\n'])
            || value.contains(['\r', '\n'])
            || !name.bytes().all(|byte| byte.is_ascii_graphic())
            || !value.bytes().all(|byte| (0x20..=0x7e).contains(&byte))
        {
            return Err(ChatError::InvalidRequest);
        }
        headers.push((name.to_owned(), value.to_owned()));
    }
    Ok(headers)
}

/// Timeouts of the HTTP agent used for streaming chat requests.
struct HttpTimeouts {
    global: Option<Duration>,
    connect: Duration,
    read: Duration,
    write: Duration,
}

fn http_timeouts() -> HttpTimeouts {
    // Long reasoning or many tools can exceed 2 min; the global cap was excessive.
    // The turn ends on [DONE], user cancellation (polled every 25 ms) or read
    // inactivity. connect and write are bounded to 10 s.
    HttpTimeouts {
        global: None,
        connect: Duration::from_secs(10),
        read: Duration::from_secs(300),
        write: Duration::from_secs(10),
    }
}

fn http_stream(
    request: ChatRequest,
    cancel: &AtomicBool,
    mut emit: impl FnMut(ChatEvent) -> Result<(), ChatError>,
) -> Result<(), ChatError> {
    let extra_headers = request_headers(&request)?;
    let timeouts = http_timeouts();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .timeout_global(timeouts.global)
        .timeout_connect(Some(timeouts.connect))
        .timeout_per_read(Some(timeouts.read))
        .timeout_per_write(Some(timeouts.write))
        .build()
        .into();
    let endpoint = format!(
        "{}/chat/completions",
        request.base_url.trim_end_matches('/')
    );
    let mut post = agent.post(&endpoint).header("Accept", "text/event-stream");
    for (name, value) in &extra_headers {
        post = post.header(name.as_str(), value.as_str());
    }
    if let Some(key) = &request.api_key {
        let mut authorization = ureq::http::HeaderValue::from_str(&format!("Bearer {key}"))
            .map_err(|_| ChatError::InvalidRequest)?;
        authorization.set_sensitive(true);
        post = post.header("Authorization", authorization);
    }
    let mut body = json!({
        "model": request.model,
        "messages": request.messages,
        "stream": true,
        "stream_options": {"include_usage": true},
    });
    if !request.tools.is_empty() {
        body["tools"] = json!(request.tools);
    }
    if let Some(temperature) = request.temperature {
        body["temperature"] = json!(temperature);
    }
    if let Some(effort) = &request.effort {
        body["reasoning_effort"] = json!(effort);
    }
    if cancel.load(Ordering::Acquire) {
        return Err(ChatError::Cancelled);
    }
    let response = post
        .header("Content-Type", "application/json")
        .send(body.to_string())
        .map_err(|_| ChatError::Network)?;
    let status = response.status().as_u16();
    let mut reader = BufReader::new(response.into_body().into_reader());
    let secret = request.api_key.as_deref();
    if !(200..300).contains(&status) {
        let mut bytes = Vec::new();
        reader
            .by_ref()
            .take(65_536)
            .read_to_end(&mut bytes)
            .map_err(|_| ChatError::Network)?;
        return Err(ChatError::Http {
            status,
            body: redact(&String::from_utf8_lossy(&bytes), secret),
        });
    }
    let mut data = String::new();
    let mut calls = CallBuffer::default();
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(ChatError::Cancelled);
        }
        let mut bytes = Vec::new();
        let count = reader
            .by_ref()
            .take(1_048_577)
            .read_until(b'\n', &mut bytes)
            .map_err(|_| ChatError::Network)?;
        if bytes.len() > 1_048_576 {
            return Err(ChatError::Malformed("SSE line exceeds 1 MiB"));
        }
        let line =
            std::str::from_utf8(&bytes).map_err(|_| ChatError::Malformed("invalid UTF-8"))?;
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() || count == 0 {
            if !data.is_empty() {
                if parse_data(data.trim_end_matches('\n'), secret, &mut calls, &mut emit)? {
                    return Ok(());
                }
                data.clear();
            }
            if count == 0 {
                return Err(ChatError::UnexpectedEof);
            }
        } else if let Some(value) = line.strip_prefix("data:") {
            data.push_str(value.strip_prefix(' ').unwrap_or(value));
            data.push('\n');
            if data.len() > 1_048_576 {
                return Err(ChatError::Malformed("SSE event exceeds 1 MiB"));
            }
        }
    }
}

fn parse_data(
    data: &str,
    secret: Option<&str>,
    calls: &mut CallBuffer,
    emit: &mut impl FnMut(ChatEvent) -> Result<(), ChatError>,
) -> Result<bool, ChatError> {
    if data.trim() == "[DONE]" {
        calls.finish(emit)?;
        return Ok(true);
    }
    let value: Value =
        serde_json::from_str(data).map_err(|_| ChatError::Malformed("invalid JSON"))?;
    if !value.is_object() {
        return Err(ChatError::Malformed("expected an object"));
    }
    if let Some(error) = value.get("error") {
        return Err(ChatError::Provider(redact(&error.to_string(), secret)));
    }
    if let Some(text) = [
        "/choices/0/delta/reasoning_content",
        "/choices/0/delta/reasoning",
        "/choices/0/delta/thinking",
        "/delta/thinking",
        "/content_block/delta/thinking",
    ]
    .into_iter()
    .filter_map(|path| value.pointer(path).and_then(Value::as_str))
    .find(|text| !text.is_empty())
    {
        emit(ChatEvent::ReasoningDelta { text: text.into() })?;
    }
    if let Some(content) = value
        .pointer("/choices/0/delta/content")
        .filter(|v| !v.is_null())
    {
        let text = content
            .as_str()
            .ok_or(ChatError::Malformed("delta content must be text"))?;
        if !text.is_empty() {
            emit(ChatEvent::Delta { text: text.into() })?;
        }
    }
    calls.push(&value)?;
    if let Some(usage) = value.get("usage").filter(|v| !v.is_null()) {
        if !usage.is_object() {
            return Err(ChatError::Malformed("invalid usage"));
        }
        let token = |value: Option<&Value>| -> Result<Option<u64>, ChatError> {
            match value {
                None | Some(Value::Null) => Ok(None),
                Some(value) => value
                    .as_u64()
                    .filter(|n| *n <= i64::MAX as u64)
                    .map(Some)
                    .ok_or(ChatError::Malformed("invalid token count")),
            }
        };
        let cost_usd = usage
            .get("cost_usd")
            .or_else(|| usage.get("cost"))
            .filter(|v| !v.is_null())
            .map(|v| {
                v.as_f64()
                    .filter(|n| n.is_finite() && *n >= 0.0)
                    .ok_or(ChatError::Malformed("invalid usage cost"))
            })
            .transpose()?;
        let cache_token = |value: Option<&Value>| -> Result<Option<u64>, ChatError> {
            match value {
                None | Some(Value::Null) => Ok(None),
                Some(value) => value
                    .as_u64()
                    .filter(|n| *n <= i64::MAX as u64)
                    .map(Some)
                    .ok_or(ChatError::Malformed("invalid cache token count")),
            }
        };
        let prompt_tokens = token(usage.get("prompt_tokens"))?;
        let input_field = token(usage.get("input_tokens"))?;
        let output_tokens = token(usage.get("completion_tokens"))?
            .or(token(usage.get("output_tokens"))?)
            .unwrap_or(0);
        let cached_tokens = usage.pointer("/prompt_tokens_details/cached_tokens");
        let explicit_cache_hit = cache_token(usage.get("prompt_cache_hit_tokens"))?
            .or(cache_token(cached_tokens)?);
        let cache_miss_tokens = cache_token(usage.get("prompt_cache_miss_tokens"))?;
        let cache_read = cache_token(usage.get("cache_read_input_tokens"))?;
        let cache_creation = cache_token(usage.get("cache_creation_input_tokens"))?;
        // Provider cache accounting contract: `prompt_tokens` is the call's input tokens and
        // already includes the cached subset (`prompt_cache_hit_tokens` for DeepSeek;
        // `prompt_tokens_details.cached_tokens` for OpenAI-compatible responses). Cache hits are
        // reported separately and never added to `input_tokens`; absent cache fields yield 0.
        // Anthropic-style usage reports only the uncached `input_tokens` plus separate cache
        // read/write fields, so the prompt sent is their sum with each cache token counted once.
        let (input_tokens, cache_hit_tokens, cache_miss_tokens) =
            if let Some(prompt_tokens) = prompt_tokens {
                (
                    prompt_tokens,
                    explicit_cache_hit.or(cache_read).unwrap_or(0),
                    cache_miss_tokens.unwrap_or(0),
                )
            } else if let Some(uncached_input) = input_field {
                let cache_hit = explicit_cache_hit.or(cache_read).unwrap_or(0);
                let cache_write = cache_creation.unwrap_or(0);
                (
                    uncached_input
                        .saturating_add(cache_hit)
                        .saturating_add(cache_write),
                    cache_hit,
                    uncached_input.saturating_add(cache_write),
                )
            } else {
                (
                    0,
                    explicit_cache_hit.or(cache_read).unwrap_or(0),
                    cache_miss_tokens.unwrap_or(0),
                )
            };
        emit(ChatEvent::Usage {
            input_tokens,
            output_tokens,
            cache_hit_tokens,
            cache_miss_tokens,
            cost_usd,
        })?;
    }
    Ok(false)
}

fn redact_delta(pending: &mut String, text: String, secret: Option<&str>) -> Option<String> {
    let Some(secret) = secret else {
        return Some(text);
    };
    pending.push_str(&text);
    *pending = redact(pending, Some(secret));
    let keep = secret
        .char_indices()
        .map(|(i, _)| i)
        .filter(|i| *i > 0 && pending.ends_with(&secret[..*i]))
        .max()
        .unwrap_or(0);
    let safe = pending.len() - keep;
    (safe > 0).then(|| pending.drain(..safe).collect())
}

fn redact(text: &str, secret: Option<&str>) -> String {
    match secret.filter(|s| !s.is_empty()) {
        Some(secret) => {
            let escaped = serde_json::to_string(secret).unwrap_or_default();
            text.replace(secret, "[REDACTED]")
                .replace(escaped.trim_matches('"'), "[REDACTED]")
        }
        None => text.into(),
    }
}

/// Arguments remain opaque until the runtime validates them. Never emit them as text.
#[derive(Default)]
struct CallBuffer {
    calls: BTreeMap<u64, ToolCall>,
    bytes: usize,
    finished: bool,
}

impl CallBuffer {
    fn push(&mut self, value: &Value) -> Result<(), ChatError> {
        if let Some(fragments) = value.pointer("/choices/0/delta/tool_calls") {
            if self.finished {
                return Err(ChatError::Malformed("tool fragments after finish"));
            }
            for fragment in fragments
                .as_array()
                .ok_or(ChatError::Malformed("invalid tool calls"))?
            {
                let index = fragment
                    .get("index")
                    .and_then(Value::as_u64)
                    .filter(|i| *i < 8)
                    .ok_or(ChatError::Malformed("maximum 8 tool calls per response"))?;
                let call = self.calls.entry(index).or_insert_with(|| ToolCall {
                    id: String::new(),
                    kind: "function".into(),
                    function: ToolFunction {
                        name: String::new(),
                        arguments: String::new(),
                    },
                });
                if fragment.get("type").is_some_and(|t| t != "function") {
                    return Err(ChatError::Malformed("unsupported tool type"));
                }
                for (part, target) in [
                    (fragment.get("id"), &mut call.id),
                    (fragment.pointer("/function/name"), &mut call.function.name),
                    (
                        fragment.pointer("/function/arguments"),
                        &mut call.function.arguments,
                    ),
                ] {
                    if let Some(part) = part {
                        let text = part
                            .as_str()
                            .ok_or(ChatError::Malformed("invalid tool fragment"))?;
                        self.bytes += text.len();
                        if self.bytes > 2 * 1024 * 1024 {
                            return Err(ChatError::Malformed("tool calls exceed 2 MiB"));
                        }
                        target.push_str(text);
                    }
                }
            }
        }
        if value
            .pointer("/choices/0/finish_reason")
            .is_some_and(|v| v == "tool_calls")
        {
            self.finished = true;
        }
        Ok(())
    }

    fn finish(
        &mut self,
        emit: &mut impl FnMut(ChatEvent) -> Result<(), ChatError>,
    ) -> Result<(), ChatError> {
        if self.calls.is_empty() {
            if self.finished {
                return Err(ChatError::Malformed("tool finish without calls"));
            }
            return Ok(());
        }
        // A stream that closes with [DONE] and complete tool calls is accepted even without a
        // `finish_reason: tool_calls`; only a finish reason without calls is malformed.
        let mut ids = std::collections::HashSet::new();
        for call in self.calls.values() {
            if call.id.trim().is_empty()
                || call.id.len() > 256
                || call.function.name.trim().is_empty()
                || call.function.name.len() > 128
                || call.function.arguments.trim().is_empty()
                || !ids.insert(&call.id)
            {
                return Err(ChatError::Malformed("incomplete or duplicate tool call"));
            }
        }
        emit(ChatEvent::ToolCalls(
            std::mem::take(&mut self.calls).into_values().collect(),
        ))
    }
}

