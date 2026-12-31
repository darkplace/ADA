//! `ada.setup.complete`: the end of the first-run wizard.
//!
//! The views compute readiness from the snapshot to enable Finish, but the shell does not trust
//! them: this command repeats the rule on the stored settings document, the provider selection and
//! the keyring presence the shell holds, and only then writes `setupCompleted = true`. A pending
//! step is a readable error and nothing is written.
//!
//! The three mandatory steps (the fourth, resources, and the fifth, extras, are optional and
//! never block):
//!
//! * `preferences`: `language` and `theme` are not empty.
//! * `orchestrator`: an available provider with a non-empty saved model, or the explicit
//!   `orchestratorSkipped` mark (no provider available in First Run).
//! * `specialist`: Default (`specialistRuntime = "default"`) or a valid CLI runtime with a
//!   non-empty `specialistModel`.
//!
//! Resources does not require local inference or Docker: a remote orchestrator completes First
//! Run without a local engine.
//!
//! Provider availability uses the same single rule as the snapshot and `ada.settings.provider.set`
//! (`providers::provider_available`): stored key, ready OpenCode CLI route (the cached fail-closed
//! `--version` probe), or configured endpoint with real detection; Command Code requires a real
//! credential; `key_required:false`/`free_tier:true` alone never suffice. A saved model without
//! entitlement (OpenCode free without CLI, paid without Console key, Command Code without
//! credential) is refused too.
//!
//! A setup that is already completed is answered as done without checking again or writing: the
//! flag is only ever set here, and "Run setup again" must not lock a person out over a key they
//! cleared afterwards.
use std::collections::{BTreeMap, BTreeSet};

use ada_store::Store;
use serde_json::{Map, Value, json};

use crate::commands::{CommandError, Env, Outcome};
use crate::providers::ProviderSelection;

pub const SETUP_COMPLETE: &str = "ada.setup.complete";

/// The mandatory steps, in wizard order. Resources is optional.
pub const REQUIRED_STEPS: [&str; 3] = ["preferences", "orchestrator", "specialist"];

fn text<'a>(doc: &'a Map<String, Value>, field: &str) -> &'a str {
    doc.get(field).and_then(Value::as_str).unwrap_or("").trim()
}

/// Why each pending mandatory step is not ready, in wizard order; empty when all three are ready.
pub fn pending(
    doc: &Map<String, Value>,
    selection: &ProviderSelection,
    presence: &BTreeMap<String, Option<bool>>,
    catalog: &crate::models::ModelCatalog,
    cli_ready: &dyn Fn(&str) -> bool,
) -> Vec<(&'static str, &'static str)> {
    pending_in(doc, selection, presence, catalog, cli_ready, &[])
}

fn pending_in(
    doc: &Map<String, Value>,
    selection: &ProviderSelection,
    presence: &BTreeMap<String, Option<bool>>,
    catalog: &crate::models::ModelCatalog,
    cli_ready: &dyn Fn(&str) -> bool,
    plugin_providers: &[String],
) -> Vec<(&'static str, &'static str)> {
    let mut pending = Vec::new();
    let selection = &crate::pair::effective_selection_pair(selection, catalog);
    if text(doc, "language").is_empty() || text(doc, "theme").is_empty() {
        pending.push(("preferences", "language and theme are required"));
    }
    let skipped = doc
        .get("orchestratorSkipped")
        .and_then(Value::as_bool)
        == Some(true);
    if skipped {
        if any_provider_available(
            doc,
            presence,
            catalog,
            cli_ready,
            plugin_providers,
        ) {
            pending.push((
                "orchestrator",
                "orchestratorSkipped is refused while a provider is available",
            ));
        }
    } else if selection.model.trim().is_empty() {
        pending.push(("orchestrator", "the default model is empty"));
    } else {
        let has_key =
            crate::providers::provider_has_key(doc, presence, &selection.provider);
        if !crate::providers::provider_available(
            doc,
            &selection.provider,
            has_key,
            catalog,
            cli_ready,
        ) {
            pending.push((
                "orchestrator",
                crate::providers::provider_auth_requirement(&selection.provider),
            ));
        } else if selection.provider == "opencode"
            && crate::providers::opencode_model_route(
                &selection.model,
                has_key,
                cli_ready("opencode"),
                catalog,
            )
            .is_none()
        {
            let reason = crate::providers::opencode_route_refusal(
                &selection.model,
                catalog,
                has_key,
                cli_ready("opencode"),
            );
            pending.push(("orchestrator", reason));
        }
    }
    let runtime = doc.get("specialistRuntime").and_then(Value::as_str).unwrap_or("").trim();
    let model = doc.get("specialistModel").and_then(Value::as_str).unwrap_or("").trim();
    let specialist_ready = match ada_domain::SpecialistRuntime::parse(runtime) {
        Ok(ada_domain::SpecialistRuntime::Default) => true,
        Ok(_) => !model.is_empty(),
        Err(_) => false,
    };
    if !specialist_ready {
        pending.push((
            "specialist",
            "a valid specialist runtime with a model (or Default) is required",
        ));
    }
    pending
}

/// Whether any provider (built-in catalog, registered custom providers, plugin/unknown ids seen in
/// presence or the catalog) is available under the single shared rule.
fn any_provider_available(
    doc: &Map<String, Value>,
    presence: &BTreeMap<String, Option<bool>>,
    catalog: &crate::models::ModelCatalog,
    cli_ready: &dyn Fn(&str) -> bool,
    plugin_providers: &[String],
) -> bool {
    let mut ids: BTreeSet<String> = ada_llm::catalog()
        .iter()
        .map(|preset| preset.id.to_owned())
        .collect();
    ids.extend(crate::providers::custom_provider_ids(doc));
    ids.extend(presence.keys().cloned());
    ids.extend(catalog.models.keys().cloned());
    ids.extend(catalog.endpoints.keys().cloned());
    ids.extend(plugin_providers.iter().cloned());
    ids.into_iter().any(|provider| {
        let has_key = crate::providers::provider_has_key(doc, presence, &provider);
        crate::providers::provider_available(doc, &provider, has_key, catalog, cli_ready)
    })
}

/// `ada.setup.complete`: validates the three mandatory steps and writes `setupCompleted = true`.
/// Returns the document that is now stored (the views get it again in the next snapshot).
/// `cli_ready` is the cached CLI route fact (OpenCode `--version` probe); the shell resolves it off
/// the UI thread and passes it in.
pub fn complete(
    store: &Store,
    env: &Env<'_>,
    selection: &ProviderSelection,
    presence: &BTreeMap<String, Option<bool>>,
    catalog: &crate::models::ModelCatalog,
    plugin_providers: &[String],
    cli_ready: &dyn Fn(&str) -> bool,
) -> Result<(Outcome, Map<String, Value>), CommandError> {
    complete_with_cli(
        store,
        env,
        selection,
        presence,
        catalog,
        plugin_providers,
        cli_ready,
    )
}

fn complete_with_cli(
    store: &Store,
    env: &Env<'_>,
    selection: &ProviderSelection,
    presence: &BTreeMap<String, Option<bool>>,
    catalog: &crate::models::ModelCatalog,
    plugin_providers: &[String],
    cli_ready: &dyn Fn(&str) -> bool,
) -> Result<(Outcome, Map<String, Value>), CommandError> {
    let healed_selection = crate::pair::effective_selection_pair(selection, catalog);
    let Value::Object(mut doc) =
        crate::settings::effective(&crate::settings::load(store)?.doc, &healed_selection)
    else {
        unreachable!("effective() is an object");
    };
    let outcome = Outcome {
        action: SETUP_COMPLETE,
        id: crate::settings::SETTINGS_KEY.into(),
        label: "setup".into(),
        project_id: None,
        created_folder: None,
        path: None,
    };
    if doc.get("setupCompleted").and_then(Value::as_bool) == Some(true) {
        return Ok((outcome, doc));
    }
    let missing = pending_in(
        &doc,
        selection,
        presence,
        catalog,
        cli_ready,
        plugin_providers,
    );
    if !missing.is_empty() {
        let list: Vec<String> = missing
            .iter()
            .map(|(step, why)| format!("{step} ({why})"))
            .collect();
        return Err(CommandError::Rejected(format!(
            "setup is not finished: {}",
            list.join("; ")
        )));
    }
    doc.insert("setupCompleted".into(), json!(true));
    let encoded = serde_json::to_string(&Value::Object(doc.clone()))
        .map_err(|error| CommandError::Rejected(format!("cannot encode the settings: {error}")))?;
    store
        .settings()
        .set(crate::settings::SETTINGS_KEY, &encoded, env.now_ms)?;
    Ok((outcome, doc))
}

