//! One atomic `(provider, model)` compatibility rule shared by every host surface.
//!
//! Open-catalog providers (`local`, `custom` and any id without an `ada_llm::catalog()` preset:
//! `custom:*`, plugin adapters) accept any bounded non-empty model id. Closed built-in presets
//! accept a model only when their real runtime catalog knows it; an empty/unknown catalog
//! tolerates a bounded id and a refreshed catalog is authoritative. No id or default is guessed.
use crate::commands::CommandError;
use crate::models::ModelCatalog;
use crate::providers::ProviderSelection;

pub const MODEL_MAX_CHARS: usize = 200;

/// Built-in `local`, built-in `custom`, and any id without an `ada_llm::catalog()` preset
/// (`custom:*`, plugin adapter ids) are open catalogs; all other built-ins are closed.
pub fn is_open_catalog_provider(provider: &str) -> bool {
    let provider = provider.trim();
    if provider.is_empty() {
        return false;
    }
    if provider == "local" || provider == "custom" {
        return true;
    }
    ada_llm::find(provider).is_none()
}

/// True when `model` is bounded non-empty and belongs to `provider` under the rule above.
/// Uses `catalog.models_for(provider)` for closed providers.
pub fn model_compatible(provider: &str, model: &str, catalog: &ModelCatalog) -> bool {
    let provider = provider.trim();
    let model = model.trim();
    if provider.is_empty() || model.is_empty() || model.chars().count() > MODEL_MAX_CHARS {
        return false;
    }
    if is_open_catalog_provider(provider) {
        return true;
    }
    let known = catalog.models_for(provider);
    known.is_empty() || known.iter().any(|listed| listed.trim() == model)
}

/// Rejects an explicitly supplied non-empty model that is incompatible with `provider`
/// with `CommandError::Input { field: "model", message: "model is not in the provider's catalog" }`.
/// A blank model is accepted here; callers that require a model (ProviderSet) keep their own
/// blank check.
pub fn validate_pair_model(
    provider: &str,
    model: &str,
    catalog: &ModelCatalog,
) -> Result<(), CommandError> {
    let model = model.trim();
    if model.is_empty() || model_compatible(provider, model, catalog) {
        return Ok(());
    }
    Err(CommandError::Input {
        field: "model",
        message: "model is not in the provider's catalog".into(),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectivePair {
    pub provider: String,
    pub model: String,
}

pub(crate) fn compatible_model(provider: &str, model: &str, catalog: &ModelCatalog) -> String {
    let model = model.trim();
    if model_compatible(provider, model, catalog) {
        model.to_owned()
    } else {
        String::new()
    }
}

/// Heals the stored default selection: keeps `provider`, emits `model = ""` when the stored model
/// is incompatible. Never guesses another model.
pub fn effective_selection_pair(
    selection: &ProviderSelection,
    catalog: &ModelCatalog,
) -> ProviderSelection {
    ProviderSelection {
        provider: selection.provider.clone(),
        model: compatible_model(&selection.provider, &selection.model, catalog),
    }
}

/// Heals a project pair: keeps `provider`, emits `model = ""` when incompatible.
pub fn effective_project_pair(
    provider: &str,
    model: &str,
    catalog: &ModelCatalog,
) -> EffectivePair {
    EffectivePair {
        provider: provider.to_owned(),
        model: compatible_model(provider, model, catalog),
    }
}

/// Task reading/routing rule. Provider = ownProvider if set else project provider (else "").
/// Candidate model = ownModel when ownProvider is set (never project.model); otherwise ownModel
/// if non-empty else project.model. Model is kept only if compatible with the resolved provider,
/// else "". Never substitutes another model.
pub fn effective_task_pair(
    task: &ada_domain::Task,
    project: Option<&ada_domain::Project>,
    catalog: &ModelCatalog,
) -> EffectivePair {
    let own_provider = task
        .provider
        .as_ref()
        .map(|provider| provider.as_str().trim())
        .filter(|provider| !provider.is_empty());
    let project_provider = project
        .map(|project| project.provider.as_str())
        .unwrap_or("");
    let provider = own_provider.unwrap_or(project_provider);
    let candidate = if own_provider.is_some() || !task.model.trim().is_empty() {
        task.model.as_str()
    } else {
        project.map(|project| project.model.as_str()).unwrap_or("")
    };
    EffectivePair {
        provider: provider.to_owned(),
        model: compatible_model(provider, candidate, catalog),
    }
}

