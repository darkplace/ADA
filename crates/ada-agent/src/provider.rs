use std::fmt;

/// Input to one synchronous completion.
///
/// `user_prompt` is the [`ada_domain::Command::StartTask`] prompt. `model` and
/// `system_prompt` come from the bus that builds the request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionRequest {
    pub model: String,
    pub system_prompt: String,
    pub user_prompt: String,
}

/// Token counts from a provider that reports them.
///
/// Both counters are present together. A provider that cannot count tokens sets
/// [`CompletionResponse::usage`] to `None` instead of inventing a zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}

/// Text returned by a [`Provider`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionResponse {
    pub text: String,
    pub usage: Option<Usage>,
}

/// The provider refused or failed the completion. There is no retry here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderError {
    pub message: String,
}

impl ProviderError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ProviderError {}

/// Synchronous model port. Implementations must not block the bus with sleep,
/// and this trait has no streaming method.
pub trait Provider {
    fn complete(&self, request: CompletionRequest) -> Result<CompletionResponse, ProviderError>;
}
