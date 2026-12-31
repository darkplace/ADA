use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ValidationError;
use crate::evidence::Evidence;
use crate::id::{MessageId, TaskId};
use crate::str_enum::str_enum;
use crate::text::require_nonblank;

str_enum!(MessageRole, "message_role", {
    User => "user",
    Assistant => "assistant",
    System => "system",
    Tool => "tool",
});

pub const MAX_ATTACHMENT_SIZE: u64 = 50 * 1024 * 1024;
/// The visible text of one user message, as the legacy `SendMessageOptions.display` caps it.
pub const MAX_DISPLAY_CHARS: usize = 2000;
/// The most view state one message may keep (`context`), as the JSON text in bytes. The legacy
/// kept the same object in `localStorage`; a form's values are a handful of field values.
pub const MAX_CONTEXT_BYTES: usize = 4 * 1024;

/// The rule of [`Message::context`]: a JSON object, and at most [`MAX_CONTEXT_BYTES`] of JSON.
/// The legacy `buildMessage({ content, context: { formState } })` only ever wrote an object.
pub fn validate_context(context: &Value) -> Result<(), ValidationError> {
    if !context.is_object() {
        return Err(ValidationError::NotAnObject {
            field: "message.context",
        });
    }
    let len = serde_json::to_string(context).map_or(usize::MAX, |text| text.len());
    if len > MAX_CONTEXT_BYTES {
        return Err(ValidationError::FieldTooLong {
            field: "message.context",
            len,
            max: MAX_CONTEXT_BYTES,
        });
    }
    Ok(())
}

fn empty_context() -> Value {
    Value::Object(serde_json::Map::new())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attachment {
    pub path: String,
    pub name: String,
    pub size: u64,
}

impl Attachment {
    pub fn validate(&self) -> Result<(), ValidationError> {
        if !std::path::Path::new(&self.path).is_absolute() {
            return Err(ValidationError::Attachment("path must be absolute"));
        }
        require_nonblank(&self.name, "attachment.name")?;
        if self.size > MAX_ATTACHMENT_SIZE {
            return Err(ValidationError::Attachment("size exceeds 50 MB"));
        }
        Ok(())
    }
}

/// One turn in a task conversation. Legacy checkpoints store LangChain blobs;
/// this is the S0 record the new store can round-trip.
///
/// `body` is the text the conversation shows. `model_text` carries what the model reads when the
/// two differ (the legacy `sendMessage(taskId, message, display)`: the person sees `display`, the
/// model gets `message`); absent, the model reads `body`, which is every turn written before this
/// field existed.
///
/// `context` is the state the message's own controls keep, per message and never per conversation
/// (the legacy `localStorage` entry `rea-harness.openui.<taskId>.<messageId>` held
/// `{ formState }`). It is not sent to the model: a view composes what to send when the person
/// continues the conversation, and the model reads that text, like the legacy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Message {
    pub id: MessageId,
    pub task_id: TaskId,
    pub role: MessageRole,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_text: Option<String>,
    /// Model reasoning attached to this assistant step. Never shown as answer text and never sent
    /// back to the provider as conversation history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    #[serde(default = "empty_context")]
    pub context: Value,
    #[serde(default)]
    pub evidence: Vec<Evidence>,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    pub created_at: i64,
    pub ordinal: i64,
}

impl Message {
    /// The text this message hands to the model, which the visible body may only shadow.
    pub fn model_content(&self) -> &str {
        self.model_text.as_deref().unwrap_or(&self.body)
    }

    pub fn validate(&self) -> Result<(), ValidationError> {
        MessageId::new(self.id.as_str())?;
        TaskId::new(self.task_id.as_str())?;
        validate_context(&self.context)?;
        if let Some(model_text) = &self.model_text {
            if self.role != MessageRole::User {
                return Err(ValidationError::ModelText);
            }
            require_nonblank(model_text, "message.model_text")?;
        }
        if let Some(reasoning) = &self.reasoning {
            if self.role != MessageRole::Assistant {
                return Err(ValidationError::Reasoning);
            }
            require_nonblank(reasoning, "message.reasoning")?;
        }
        if !self.attachments.is_empty() && self.role != MessageRole::User {
            return Err(ValidationError::Attachment(
                "only user messages may attach files",
            ));
        }
        for attachment in &self.attachments {
            attachment.validate()?;
        }
        let has_calls = self.role == MessageRole::Assistant
            && self
                .evidence
                .iter()
                .any(|e| e.kind == crate::EvidenceKind::ToolCall);
        let has_result = self.role == MessageRole::Tool
            && self
                .evidence
                .iter()
                .any(|e| e.kind == crate::EvidenceKind::ToolResult);
        let has_reasoning = self.reasoning.is_some();
        if !has_calls && !has_result && !has_reasoning {
            require_nonblank(&self.body, "message.body")?;
        }
        if self.evidence.iter().any(|e| {
            (e.kind == crate::EvidenceKind::ToolCall && self.role != MessageRole::Assistant)
                || (e.kind == crate::EvidenceKind::ToolResult && self.role != MessageRole::Tool)
        }) {
            return Err(ValidationError::EvidenceClaim);
        }
        if self.evidence.len() > 100 {
            return Err(ValidationError::FieldTooLong {
                field: "message.evidence",
                len: self.evidence.len(),
                max: 100,
            });
        }
        for item in &self.evidence {
            item.validate()?;
        }
        if self.created_at < 0 {
            return Err(ValidationError::BelowMinimum {
                field: "message.created_at",
                min: 0,
                got: self.created_at,
            });
        }
        if self.ordinal < 0 {
            return Err(ValidationError::BelowMinimum {
                field: "message.ordinal",
                min: 0,
                got: self.ordinal,
            });
        }
        Ok(())
    }
}

/// OpenAI-compatible call envelope, retained verbatim in evidence for replay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolCall {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub function: ToolFunction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolFunction {
    pub name: String,
    pub arguments: String,
}

