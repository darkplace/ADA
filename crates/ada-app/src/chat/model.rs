//! A single blocking chat completion against a resolved provider.
//!
//! The orchestrator's own stream lives in [`crate::chat`]; this module is for the calls the shell
//! makes beside it: the configured small model (the recap, `runner.ts:1861`) and the independent
//! goal audit (`orchestrator/goal.ts`). Both are plain questions with no tools, so they use
//! `ada_llm::chat::stream_chat` and keep the text here instead of forwarding deltas to a view.
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use ada_llm::chat::{ChatEvent, ChatMessage, ChatRequest};
use ada_store::Keyring;
use serde_json::Value;

use super::ChatError;

/// A provider, endpoint, key and model ready for one request.
#[derive(Clone)]
pub(crate) struct Plan {
    pub provider: String,
    pub base_url: String,
    pub api_key: Option<String>,
    /// Where `api_key` came from (metadata only: no anonymous retry exists for user keys).
    pub key_source: Option<crate::providers::KeySource>,
    pub model: String,
    /// Classified free-model flag from the provider catalog metadata only. OpenCode free models
    /// are CLI-routed-only and never run through a plain HTTP completion.
    pub is_free: bool,
    /// The reasoning levels the endpoint declares; empty sends none.
    pub efforts: Vec<String>,
    /// Optional provider-specific session header name (e.g. `x-opencode-session`).
    pub session_header: Option<&'static str>,
}

impl std::fmt::Debug for Plan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Plan")
            .field("provider", &self.provider)
            .field("base_url", &self.base_url)
            .field("api_key", &self.api_key.as_ref().map(|_| "[REDACTED]"))
            .field("key_source", &self.key_source)
            .field("model", &self.model)
            .field("is_free", &self.is_free)
            .field("efforts", &self.efforts)
            .field("session_header", &self.session_header)
            .finish()
    }
}

impl Plan {
    /// The first effort the provider declares (declaration order), so background calls ask for
    /// the provider's own minimum without a hardcoded list of level names.
    pub fn lowest_effort(&self) -> Option<String> {
        self.efforts.first().cloned()
    }
}

/// Resolves `provider` and `model` from the settings document. The key rule is the legacy
/// `keyFor` (`runner.ts:136`): a provider that does not require a key is called with a placeholder
/// its server ignores; one that does, without a saved key, is not callable. OpenCode models marked
/// free by catalog metadata are CLI-routed-only in the chat turn, so plain completions refuse them
/// with an honest error; other OpenCode models require the real Console key.
pub(crate) fn plan(
    settings: &Value,
    keyring: &dyn Keyring,
    catalog: &crate::models::ModelCatalog,
    provider: &str,
    model: &str,
) -> Result<Plan, ChatError> {
    let info = crate::providers::resolve(settings, provider).ok_or(ChatError::UnknownProvider)?;
    if info.base_url.trim().is_empty() {
        return Err(ChatError::MissingEndpoint);
    }
    let model = model.trim();
    if model.is_empty() {
        return Err(ChatError::MissingModel);
    }
    let free = crate::models::model_is_free(&info.id, model, catalog.free_for(&info.id, model));
    if info.id == "opencode" && free {
        return Err(ChatError::OpenCodeCliOnly);
    }
    let configured =
        crate::providers::configured_key_with_source(settings, Some(keyring), &info.id);
    let key_source = configured.as_ref().map(|key| key.source);
    let api_key = configured.map(|key| key.value);
    let key_required = info.key_required || (info.id == "opencode" && !free);
    if key_required && api_key.is_none() {
        return Err(ChatError::MissingKey);
    }
    let efforts = catalog.declared_efforts(&info.id, model, &info.efforts);
    Ok(Plan {
        provider: info.id,
        base_url: info.base_url,
        api_key,
        key_source,
        model: model.to_owned(),
        is_free: free,
        efforts,
        session_header: info.session_header,
    })
}

/// The configured small model: `smallModelProvider` with `smallModel`, or the provider's first
/// model when none is named (`smallModelFor`, `runner.ts:480`). `Ok(None)` when it is not
/// configured; an OpenCode free model is `Err(ChatError::OpenCodeCliOnly)` so callers report the
/// honest refusal instead of silently routing elsewhere.
pub(crate) fn small(
    settings: &Value,
    keyring: &dyn Keyring,
    catalog: &crate::models::ModelCatalog,
) -> Result<Option<Plan>, ChatError> {
    let Some((provider, model)) = crate::providers::small_model(settings) else {
        return Ok(None);
    };
    plan(settings, keyring, catalog, &provider, &model).map(Some)
}

#[derive(Debug)]
pub(crate) struct Completion {
    pub text: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_usd: f64,
}

/// One chat completion with the answer collected. Cancellation, redirects and the HTTP deadlines
/// are [`ada_llm::chat::stream_chat`]'s; a cancellation stops before the provider is dialled.
pub(crate) fn complete(
    plan: &Plan,
    system: &str,
    user: &str,
    effort: Option<String>,
    cancel: Arc<AtomicBool>,
) -> Result<Completion, ChatError> {
    complete_with(
        plan,
        system,
        user,
        effort,
        cancel,
        |request, cancel, events| ada_llm::chat::stream_chat(request, cancel, events),
    )
}

fn complete_with(
    plan: &Plan,
    system: &str,
    user: &str,
    effort: Option<String>,
    cancel: Arc<AtomicBool>,
    mut transport: impl FnMut(
        ChatRequest,
        Arc<AtomicBool>,
        &mut dyn FnMut(ChatEvent),
    ) -> Result<(), ada_llm::chat::ChatError>,
) -> Result<Completion, ChatError> {
    if plan.provider == "opencode" && plan.is_free {
        return Err(ChatError::OpenCodeCliOnly);
    }
    if cancel.load(Ordering::Acquire) {
        return Err(ada_llm::chat::ChatError::Cancelled.into());
    }
    let request = ChatRequest {
        base_url: plan.base_url.clone(),
        api_key: plan.api_key.clone(),
        model: plan.model.clone(),
        messages: vec![
            ChatMessage {
                role: "system".into(),
                content: system.to_owned(),
                ..Default::default()
            },
            ChatMessage {
                role: "user".into(),
                content: user.to_owned(),
                ..Default::default()
            },
        ],
        temperature: None,
        effort,
        session_header: plan
            .session_header
            .map(|name| (name.to_owned(), uuid::Uuid::new_v4().to_string())),
        tools: Vec::new(),
    };
    let mut text = String::new();
    let mut input_tokens = 0u64;
    let mut output_tokens = 0u64;
    let mut cost_usd = 0.0f64;
    {
        let mut on_event = |event: ChatEvent| match event {
            ChatEvent::Delta { text: delta } => text.push_str(&delta),
            ChatEvent::Usage {
                input_tokens: input,
                output_tokens: output,
                cost_usd: cost,
                ..
            } => {
                input_tokens = input_tokens.saturating_add(input);
                output_tokens = output_tokens.saturating_add(output);
                cost_usd = (cost_usd + cost.unwrap_or(0.0)).min(f64::MAX);
            }
            ChatEvent::ReasoningDelta { .. }
            | ChatEvent::ToolCalls(_)
            | ChatEvent::Done
            | ChatEvent::Error(_) => (),
        };
        super::send_with_cli_retry(
            request,
            &plan.provider,
            plan.key_source,
            cancel,
            &mut on_event,
            &mut transport,
        )?;
    }
    if text.trim().is_empty() {
        return Err(ChatError::EmptyResponse);
    }
    Ok(Completion {
        text,
        input_tokens,
        output_tokens,
        cost_usd,
    })
}

