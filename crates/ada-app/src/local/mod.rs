//! Local Endpoint and Local Reversing Boost (`ada.local.*`, wave 4 slice 1.2).
//!
//! ADA only knows an OpenAI-compatible endpoint URL and a model id. All HTTP requests and `r2`
//! probes run on worker threads via [`crate::wave4::spawn`] (rule 45).
pub mod r2;

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::assets::is_local_endpoint;
use crate::wave4::{Ctx, Emit, cap, http, spawn};

pub const MODELS: &str = "ada.local.models";
pub const TEST: &str = "ada.local.test";
pub const TOOL_STATUS: &str = "ada.local.toolStatus";
pub const COMMANDS: [&str; 3] = [MODELS, TEST, TOOL_STATUS];

/// Entry point for all `ada.local.*` posts.
pub fn handle(action: &'static str, data: Value, ctx: Ctx, emit: Emit) {
    let input = data.clone();
    spawn(action, data, emit, move || match action {
        MODELS => models(&input, &ctx),
        TEST => test_endpoint(&input, &ctx),
        TOOL_STATUS => r2::tool_status(&ctx.settings),
        _ => json!({ "error": format!("unknown local command {action}") }),
    });
}

fn configured_endpoint(data: &Value, settings: &Value) -> String {
    data["url"]
        .as_str()
        .or_else(|| data["endpoint"].as_str())
        .or_else(|| settings["localEndpoint"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("")
        .to_owned()
}

fn models(data: &Value, ctx: &Ctx) -> Value {
    let endpoint = configured_endpoint(data, &ctx.settings);
    let override_base = (!endpoint.is_empty()).then_some(endpoint.as_str());
    let keyring = ctx.keyring.as_ref().ok().map(|ring| ring.as_ref());
    let refresh = crate::models::refresh_provider(
        &ctx.settings,
        keyring,
        &ctx.data_dir,
        "local",
        override_base,
    );
    if let Some(error) = refresh.error {
        return json!({ "models": [], "error": error });
    }
    let rows: Vec<Value> = refresh
        .data
        .models
        .iter()
        .map(|id| json!({ "id": id, "name": id }))
        .collect();
    json!({ "models": rows, "error": Value::Null })
}

fn test_endpoint(data: &Value, ctx: &Ctx) -> Value {
    let endpoint = r2::openai_base_url(&configured_endpoint(data, &ctx.settings));
    if endpoint.is_empty() {
        return json!({
            "ok": false,
            "url": endpoint,
            "error": "Set the local endpoint first.",
        });
    }
    if !is_local_endpoint(&endpoint) {
        return json!({
            "ok": false,
            "url": endpoint,
            "error": "The local model endpoint must be localhost or a private address.",
        });
    }
    let keyring = ctx.keyring.as_ref().ok().map(|ring| ring.as_ref());
    let mut chosen = data["model"]
        .as_str()
        .or_else(|| ctx.settings["localModel"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_default();
    if chosen.is_empty() {
        let refresh = crate::models::refresh_provider(
            &ctx.settings,
            keyring,
            &ctx.data_dir,
            "local",
            Some(&endpoint),
        );
        match refresh.data.models.into_iter().next() {
            Some(model) => chosen = model,
            None => {
                return json!({
                    "ok": false,
                    "url": endpoint,
                    "error": refresh.error.unwrap_or_else(|| "Set the local model in Settings first.".to_owned()),
                });
            }
        }
    }
    if chosen.is_empty() {
        return json!({
            "ok": false,
            "url": endpoint,
            "error": "Set the local model in Settings first.",
        });
    }
    let started = Instant::now();
    let body = json!({
        "model": chosen,
        "messages": [{ "role": "user", "content": "Reply with OK." }],
        "max_tokens": 16,
        "temperature": 0,
        "stream": false,
    });
    let url = format!("{endpoint}/chat/completions");
    let mut headers: Vec<(&str, String)> = Vec::new();
    let credential = crate::providers::resolve_credential(
        &ctx.settings,
        keyring,
        "local",
        &crate::providers::KeySources::live(),
    );
    if let Some(credential) = &credential {
        headers.push(("Authorization", format!("Bearer {}", credential.value)));
    }
    let credential_source = credential
        .as_ref()
        .map(|credential| credential.source)
        .unwrap_or(crate::providers::CredentialSource::None);
    match http("POST", &url, &headers, Some(&body), Duration::from_secs(60), 1024 * 1024) {
        Ok((status, text)) if (200..300).contains(&status) => {
            let reply_text = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| v["choices"][0]["message"]["content"].as_str().map(str::to_owned))
                .unwrap_or_else(|| "OK".into());
            json!({
                "ok": true,
                "url": endpoint,
                "model": chosen,
                "latencyMs": started.elapsed().as_millis() as u64,
                "detail": cap(reply_text.trim(), 120),
            })
        }
        Ok((status, _)) if status == 401 || status == 403 => json!({
            "ok": false,
            "url": endpoint,
            "model": chosen,
            "latencyMs": started.elapsed().as_millis() as u64,
            "error": crate::providers::auth_rejection_message(
                "local",
                credential_source,
                Some(status),
            ),
        }),
        Ok((status, text)) => json!({
            "ok": false,
            "url": endpoint,
            "model": chosen,
            "latencyMs": started.elapsed().as_millis() as u64,
            "error": format!("HTTP {status}: {}", cap(text.trim(), 300)),
        }),
        Err(err) => json!({
            "ok": false,
            "url": endpoint,
            "model": chosen,
            "latencyMs": started.elapsed().as_millis() as u64,
            "error": err,
        }),
    }
}

