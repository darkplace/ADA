//! FREE mode's provider chain (legacy `orchestrator/freechain.ts`).
//!
//! The task keeps its primary target; when a target answers a quota or health error the same
//! request is replayed against the next one — OpenRouter's free router, then the local model — and
//! the thread, the tools and the checkpoints stay exactly as they were: only the HTTP endpoint,
//! the key and the model id change.
//!
//! OpenCode free models (catalog free flag metadata) are CLI-routed-only: they are excluded from
//! HTTP fallback/rotation targets entirely (a CLI primary resolves without an HTTP chain). Other
//! OpenCode targets require the real Console key.
use std::{
    collections::HashSet,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use ada_llm::chat::{ChatEvent, ChatRequest};
use ada_store::Keyring;
use serde_json::Value;

use ada_llm::chat::ChatError;
use crate::providers::CredentialSource;

/// One endpoint the same request may be replayed against.
#[derive(Debug, Clone)]
pub(crate) struct Target {
    /// `primary`, `openrouter-free`, `local` or `chain:<provider>:<account>:<model>`.
    pub id: String,
    pub provider: String,
    pub label: String,
    pub base_url: String,
    pub api_key: Option<String>,
    /// Origin of `api_key` (metadata only: never dropped for an anonymous retry).
    pub key_source: Option<CredentialSource>,
    pub model: String,
    /// Free-model classification from the caller's catalog metadata only. OpenCode free models
    /// are CLI-routed-only and never HTTP fallback targets.
    pub is_free: bool,
    pub effort: Option<String>,
}

/// The user's own orchestrator chain targets (`describeOrchestratorTargets`, legacy
/// `orchestrator/freechain.ts`), resolved against Settings and the keyring. The local target is
/// the endpoint and model from Settings (`localEndpoint` + `localModel`).
pub(crate) fn orchestrator_targets(
    settings: &Value,
    keyring: &dyn Keyring,
    catalog: &crate::models::ModelCatalog,
    choices: &[ada_domain::OrchestratorChoice],
    fallback_effort: ada_domain::OrchestratorEffort,
) -> Vec<Target> {
    let mut out = Vec::new();
    for choice in choices {
        if choice.runtime.is_some() {
            continue;
        }
        let Some(info) = crate::providers::resolve(settings, choice.provider.as_str()) else {
            continue;
        };
        let model = choice.model.trim();
        if info.base_url.trim().is_empty() || model.is_empty() {
            continue;
        }
        let free = crate::models::model_is_free(&info.id, model, catalog.free_for(&info.id, model));
        // OpenCode free models are CLI-routed-only and never HTTP fallback targets.
        if info.id == "opencode" && free {
            continue;
        }
        let configured = crate::providers::resolve_credential(
            settings,
            Some(keyring),
            &info.id,
            &crate::providers::KeySources::live(),
        );
        let key_source = configured.as_ref().map(|key| key.source);
        let api_key = configured.map(|key| key.value);
        let key_required = info.key_required || info.id == "opencode";
        if key_required && api_key.is_none() {
            continue;
        }
        let wanted = choice.effort.unwrap_or(fallback_effort);
        let declared = catalog.declared_efforts(&info.id, model);
        let effort = (wanted != ada_domain::OrchestratorEffort::Default
            && declared.iter().any(|level| level == wanted.as_str()))
        .then(|| wanted.as_str().to_owned());
        out.push(Target {
            id: format!(
                "chain:{}:{}:{}",
                choice.provider.as_str(),
                choice.account.as_deref().unwrap_or("default"),
                model
            ),
            provider: info.id,
            label: format!("{} · {}", info.label, model),
            base_url: info.base_url,
            api_key,
            key_source,
            model: model.to_owned(),
            is_free: free,
            effort,
        });
    }
    out
}

/// The ordered chain for a turn (`buildFreeChain`): the built targets, in the written order, with
/// the defaults appended and the disabled ids left out. Empty when FREE mode is off.
pub(crate) fn targets(
    settings: &Value,
    keyring: &dyn Keyring,
    catalog: &crate::models::ModelCatalog,
    primary: Target,
) -> Vec<Target> {
    if settings.get("freeModeEnabled").and_then(Value::as_bool) != Some(true) {
        return Vec::new();
    }
    let mut built = Vec::new();
    if primary.provider == "opencode"
        && (primary.is_free
            || primary.api_key.as_deref().is_none_or(|key| key.trim().is_empty()))
    {
        // A CLI-routed (or keyless paid) OpenCode primary never participates in an HTTP chain.
        return Vec::new();
    }
    if !primary.base_url.trim().is_empty() && !primary.model.trim().is_empty() {
        built.push(primary.clone());
    }
    // The OpenRouter free fallback target derives its model only from catalog free metadata; if
    // the provider declares no free model in the runtime catalog, no fallback target is added.
    if let Some(free_model) = catalog.first_free_model("openrouter")
        && !(primary.provider == "openrouter" && primary.model == free_model)
        && let Some(key) = crate::providers::resolve_credential(
            settings,
            Some(keyring),
            "openrouter",
            &crate::providers::KeySources::live(),
        )
    {
        let (provider_label, base_url) = crate::providers::resolve(settings, "openrouter")
            .map(|info| (info.label, info.base_url))
            .unwrap_or_else(|| ("openrouter".to_owned(), String::new()));
        built.push(Target {
            id: "openrouter-free".into(),
            provider: "openrouter".into(),
            label: format!("{provider_label} · {free_model}"),
            base_url,
            api_key: Some(key.value),
            key_source: Some(key.source),
            is_free: crate::models::model_is_free(
                "openrouter",
                &free_model,
                catalog.free_for("openrouter", &free_model),
            ),
            model: free_model,
            effort: None,
        });
    }
    let local_model = settings
        .get("localModel")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let local_base = settings
        .get("localEndpoint")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if !local_model.is_empty() && !local_base.is_empty() {
        let local_key = crate::providers::resolve_credential(
            settings,
            Some(keyring),
            "local",
            &crate::providers::KeySources::live(),
        );
        let key_source = local_key.as_ref().map(|key| key.source);
        built.push(Target {
            id: "local".into(),
            provider: "local".into(),
            label: format!("Local · {}", local_model),
            base_url: crate::local::r2::openai_base_url(local_base),
            api_key: local_key.map(|key| key.value),
            key_source,
            model: local_model.to_owned(),
            is_free: false,
            effort: primary.effort.clone(),
        });
    }
    let disabled: HashSet<&str> = settings
        .get("freeChainDisabled")
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mut order: Vec<String> = settings
        .get("freeChainOrder")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    for id in ["primary", "openrouter-free", "local"] {
        if !order.iter().any(|listed| listed == id) {
            order.push(id.to_owned());
        }
    }
    let mut by_id: Vec<Target> = built;
    order
        .into_iter()
        .filter(|id| !disabled.contains(id.as_str()))
        .filter_map(|id| {
            let index = by_id.iter().position(|target| target.id == id)?;
            Some(by_id.remove(index))
        })
        .collect()
}

/// Whether a failed response may be replayed on the next target (legacy `RETRYABLE`). Auth
/// rejections never rotate: the chain reports the primary's rejection instead of hiding it.
fn retryable(error: &ChatError) -> bool {
    if super::context_window_message(error).is_some() {
        return false;
    }
    if super::auth_rejection_status(error).is_some() {
        return false;
    }
    match error {
        ChatError::Http { status, .. } => {
            matches!(*status, 400 | 402 | 403 | 404 | 408 | 409 | 413 | 422 | 429) || *status >= 500
        }
        // A connection that never answered or a stream cut before [DONE] is retried once by the
        // caller on the same model/session, not rotated to another target.
        ChatError::Network | ChatError::UnexpectedEof => false,
        _ => false,
    }
}

/// Replays one request across `targets`, in order, and reports the rotation through
/// `on_fallback` (the caller records the legacy `model.fallback` event). The target that answered
/// moves to the front for the next call of the same turn.
#[allow(clippy::too_many_arguments, dead_code)]
pub(crate) fn stream(
    request: ChatRequest,
    targets: &mut Vec<Target>,
    cancel: Arc<AtomicBool>,
    on_event: &mut dyn FnMut(ChatEvent),
    on_fallback: &mut dyn FnMut(&Target, &Target, u16),
    transport: &mut impl FnMut(
        ChatRequest,
        Arc<AtomicBool>,
        &mut dyn FnMut(ChatEvent),
    ) -> Result<(), ada_llm::chat::ChatError>,
) -> Result<(), ChatError> {
    stream_with_jev(
        request,
        targets,
        None,
        cancel,
        on_event,
        on_fallback,
        transport,
    )
}

/// Same as [`stream`], consulting Jev (`jev::choice_ref`) to pick the next fallback candidate
/// when `settings.jevEnabled == true` and more than one untried target remains.
#[allow(clippy::too_many_arguments)]
pub(crate) fn stream_with_jev(
    request: ChatRequest,
    targets: &mut Vec<Target>,
    jev_ctx: Option<(&Value, &dyn Keyring)>,
    cancel: Arc<AtomicBool>,
    on_event: &mut dyn FnMut(ChatEvent),
    on_fallback: &mut dyn FnMut(&Target, &Target, u16),
    transport: &mut impl FnMut(
        ChatRequest,
        Arc<AtomicBool>,
        &mut dyn FnMut(ChatEvent),
    ) -> Result<(), ada_llm::chat::ChatError>,
) -> Result<(), ChatError> {
    if targets.is_empty() {
        on_event(ChatEvent::Error(ada_llm::chat::ChatError::Network));
        return Err(ada_llm::chat::ChatError::Network.into());
    }
    let mut remaining: Vec<usize> = (0..targets.len()).collect();
    let mut current_pos = 0usize;
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(ada_llm::chat::ChatError::Cancelled.into());
        }
        let index = remaining.remove(current_pos);
        let target = targets[index].clone();
        if target.provider == "opencode" && target.is_free {
            // A free OpenCode model can never leave through HTTP, even if a caller built a target
            // manually outside `targets`/`orchestrator_targets`.
            let error =
                ada_llm::chat::ChatError::Provider(crate::chat::OPENCODE_CLI_PLAIN_MESSAGE.to_owned());
            on_event(ChatEvent::Error(error.clone()));
            return Err(error.into());
        }
        let mut attempt = request.clone();
        attempt.base_url.clone_from(&target.base_url);
        attempt.model.clone_from(&target.model);
        attempt.api_key.clone_from(&target.api_key);
        attempt.effort.clone_from(&target.effort);
        attempt.messages = ada_llm::chat::normalize_thread_for_target(
            &attempt.messages,
            &target.provider,
            &target.model,
        );
        let mut forwarded = false;
        let result = {
            let mut forward = |event: ChatEvent| match event {
                ChatEvent::Done => {}
                ChatEvent::Error(_) => {}
                other => {
                    forwarded = true;
                    on_event(other);
                }
            };
            super::send_with_cli_retry(
                attempt,
                &target.provider,
                target.key_source,
                cancel.clone(),
                &mut forward,
                &mut *transport,
            )
        };
        match result {
            Ok(()) => {
                on_event(ChatEvent::Done);
                if index > 0 {
                    let winner = targets.remove(index);
                    targets.insert(0, winner);
                }
                return Ok(());
            }
            Err(error) => {
                if !forwarded && !remaining.is_empty() && retryable(&error) {
                    let status = match &error {
                        ChatError::Http { status, .. } => *status,
                        _ => 0,
                    };
                    current_pos = pick_next_target(
                        targets,
                        &remaining,
                        &target,
                        status,
                        jev_ctx,
                    );
                    on_fallback(&target, &targets[remaining[current_pos]], status);
                    continue;
                }
                on_event(ChatEvent::Error(error.clone()));
                return Err(error);
            }
        }
    }
}

fn pick_next_target(
    targets: &[Target],
    remaining: &[usize],
    failed: &Target,
    status: u16,
    jev_ctx: Option<(&Value, &dyn Keyring)>,
) -> usize {
    if remaining.len() < 2 {
        return 0;
    }
    let Some((settings, keyring)) = jev_ctx else {
        return 0;
    };
    if !crate::jev::enabled(settings) {
        return 0;
    }
    let options: Vec<(String, String)> = remaining
        .iter()
        .map(|&idx| {
            let t = &targets[idx];
            (
                t.id.clone(),
                format!("{} ({} / {})", t.label, t.provider, t.model),
            )
        })
        .collect();
    let state = serde_json::json!({
        "failed": { "id": failed.id, "provider": failed.provider, "model": failed.model, "status": status },
        "candidates": remaining.iter().map(|&idx| {
            let t = &targets[idx];
            serde_json::json!({ "id": t.id, "provider": t.provider, "model": t.model })
        }).collect::<Vec<_>>(),
    });
    let question = "The active orchestrator model failed. Pick the next fallback target from the remaining chain.";
    if let Some(answer) = crate::jev::choice_ref(settings, keyring, &state, question, &options)
        && let Some(pos) = remaining.iter().position(|&idx| targets[idx].id == answer.choice)
    {
        return pos;
    }
    0
}

