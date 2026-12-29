use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::ValidationError;
use crate::id::ProviderId;
use crate::str_enum::str_enum;
use crate::text::{is_http_url, require_text};

/// Built-in provider ids from the legacy `PROVIDER_IDS` list. Custom ids are also valid.
pub const BUILTIN_PROVIDER_IDS: &[&str] = &[
    "openrouter",
    "deepseek",
    "opencode-go",
    "opencode",
    "commandcode",
    "freellmapi",
    "local",
    "custom",
];

str_enum!(ProviderKind, "provider_kind", {
    OpenRouter => "openrouter",
    OpenAi => "openai",
});

/// A model provider the core can name. S0 does not call the network.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Provider {
    pub id: ProviderId,
    pub label: String,
    pub kind: ProviderKind,
    /// Empty when the endpoint is not configured yet. Otherwise `http://` or `https://`.
    pub base_url: String,
    pub key_required: bool,
    pub default_model: String,
    pub models: Vec<String>,
}

impl Provider {
    pub fn validate(&self) -> Result<(), ValidationError> {
        ProviderId::new(self.id.as_str())?;
        require_text(&self.label, "provider.label", 120)?;
        require_text(&self.default_model, "provider.default_model", 200)?;
        if self.models.is_empty() || !self.models_are_unique() {
            return Err(ValidationError::ProviderModel {
                id: self.id.as_str().to_owned(),
            });
        }
        for model in &self.models {
            require_text(model, "provider.model", 200)?;
        }
        if !self.models.iter().any(|model| model == &self.default_model) {
            return Err(ValidationError::ProviderModel {
                id: self.id.as_str().to_owned(),
            });
        }
        if !self.base_url.is_empty()
            && (self.base_url.chars().count() > 1_000 || !is_http_url(&self.base_url))
        {
            return Err(ValidationError::ProviderUrl {
                id: self.id.as_str().to_owned(),
            });
        }
        Ok(())
    }

    fn models_are_unique(&self) -> bool {
        let mut seen = BTreeSet::new();
        self.models.iter().all(|model| seen.insert(model.as_str()))
    }
}
