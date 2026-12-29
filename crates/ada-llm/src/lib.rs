//! Built-in provider identity and a blocking OpenAI-compatible streaming client.
//!
//! The catalog here carries only stable product identity: id, label, endpoint URL, whether the
//! person may edit that URL, whether a key is required, the key placeholder and the wire session
//! header. Model ids, default models, context windows and reasoning levels are mutable provider
//! data and come from the runtime model catalog (`ada-app::models`), never from this crate.
#![forbid(unsafe_code)]

pub mod chat;

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderKind {
    OpenRouter,
    OpenAI,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderPreset {
    pub id: &'static str,
    pub label: &'static str,
    pub kind: ProviderKind,
    pub base_url: &'static str,
    pub editable_base_url: bool,
    pub key_required: bool,
    pub key_placeholder: &'static str,
    /// Wire protocol header the provider expects for a request (not mutable model data).
    pub session_header: Option<&'static str>,
    /// Provider publishes a public catalog with free models that can be listed without a key.
    pub free_tier: bool,
}

const PROVIDERS: &[ProviderPreset] = &[
    ProviderPreset {
        id: "openrouter",
        label: "OpenRouter",
        kind: ProviderKind::OpenRouter,
        base_url: "https://openrouter.ai/api/v1",
        editable_base_url: false,
        key_required: true,
        key_placeholder: "OpenRouter API key",
        session_header: None,
        free_tier: false,
    },
    ProviderPreset {
        id: "deepseek",
        label: "DeepSeek",
        kind: ProviderKind::OpenAI,
        base_url: "https://api.deepseek.com",
        editable_base_url: true,
        key_required: true,
        key_placeholder: "DeepSeek API key",
        session_header: None,
        free_tier: false,
    },
    ProviderPreset {
        id: "opencode-go",
        label: "OpenCode Go",
        kind: ProviderKind::OpenAI,
        base_url: "https://opencode.ai/zen/go/v1",
        editable_base_url: false,
        key_required: true,
        key_placeholder: "oc_sk_…",
        session_header: Some("x-opencode-session"),
        free_tier: false,
    },
    ProviderPreset {
        id: "opencode",
        label: "OpenCode Zen",
        kind: ProviderKind::OpenAI,
        base_url: "https://opencode.ai/inference/openai/v1",
        editable_base_url: false,
        key_required: false,
        key_placeholder: "OPENCODE_API_KEY",
        session_header: None,
        free_tier: true,
    },
    ProviderPreset {
        id: "commandcode",
        label: "Command Code",
        kind: ProviderKind::OpenAI,
        base_url: "https://api.commandcode.ai/provider/v1",
        editable_base_url: false,
        key_required: true,
        key_placeholder: "user_…",
        session_header: Some("CommandCode-Session-Id"),
        free_tier: true,
    },
    ProviderPreset {
        id: "freellmapi",
        label: "FreeLLMAPI",
        kind: ProviderKind::OpenAI,
        base_url: "http://127.0.0.1:31415/v1",
        editable_base_url: true,
        key_required: true,
        key_placeholder: "API key",
        session_header: None,
        free_tier: false,
    },
    ProviderPreset {
        id: "local",
        label: "Local engine",
        kind: ProviderKind::OpenAI,
        base_url: "http://127.0.0.1:8080/v1",
        editable_base_url: true,
        key_required: false,
        key_placeholder: "",
        session_header: None,
        free_tier: false,
    },
    ProviderPreset {
        id: "custom",
        label: "OpenAI-compatible",
        kind: ProviderKind::OpenAI,
        base_url: "",
        editable_base_url: true,
        key_required: false,
        key_placeholder: "API key",
        session_header: None,
        free_tier: false,
    },
];

pub fn catalog() -> &'static [ProviderPreset] {
    PROVIDERS
}

pub fn find(id: &str) -> Option<&'static ProviderPreset> {
    PROVIDERS.iter().find(|provider| provider.id == id)
}

pub fn default() -> &'static ProviderPreset {
    &PROVIDERS[0]
}

