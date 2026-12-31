//! The legacy settings document, ported: one JSON object stored under `app.settings` in the
//! existing `settings` table (the key the legacy app used), plus the typed `ada.settings.save`,
//! `ada.settings.reset` and `ada.settings.import` commands that are the only way the views
//! change it.
//!
//! * Defaults: [`defaults`] is the legacy `DEFAULT_SETTINGS`, field for field, nested objects
//!   included, except `closeToTray`: this port starts with it off, so closing the window closes the
//!   app; the Settings switch turns the legacy behaviour on. A stored document is merged over it
//!   ([`merge`]): a field the document lacks takes its default, a field the app does not know is
//!   kept untouched.
//! * Provider and model: the single source of truth is the provider backend
//!   (`provider.default` / `model.default`, [`crate::providers::ProviderSettings`]). The
//!   document's `provider` and `model` are a mirror of it: every snapshot and every save writes
//!   the selection into them, `ada.settings.provider.set` updates a stored document in the same
//!   transaction. A nonempty orchestrator chain may change the selection in that same transaction;
//!   other document saves reject a provider/model that differs from the selection.
//! * Save: the post is the whole settings object. It is validated (object, known top-level
//!   fields typed like their default, and the ranges of the General group), deep-merged over the
//!   stored document so fields the post leaves out and fields nobody knows survive, and written
//!   once. Nothing here builds SQL; the store owns that.
//! * Reset: the legacy `resetSettings` — the defaults document, through the same validation and
//!   write as a save. It returns the document it wrote, like a save.
//! * Import: the legacy `importSettings` — the host opens its JSON file dialog (on its own thread,
//!   through [`crate::fs_pick`]), reads the file, drops the internal `setupCompleted`, validates
//!   the patch strictly (the legacy `SettingsPatch` is `.strict()`) and applies it as a patch.
//!   `provider` and `model` belong to the provider backend and are taken from the local selection.
use std::path::Path;
use std::sync::Arc;

use ada_store::Store;
use serde_json::{Map, Value, json};

use crate::commands::{CommandError, Env, Outcome};
use crate::platform::dirs::TargetOs;
use crate::providers::ProviderSelection;

pub const SETTINGS_KEY: &str = "app.settings";
pub const SETTINGS_SAVE: &str = "ada.settings.save";
pub const SETTINGS_RESET: &str = "ada.settings.reset";
pub const SETTINGS_IMPORT: &str = "ada.settings.import";
pub const SETTINGS_EXPORT: &str = "ada.settings.export";
pub const SETTINGS_EXPORTED: &str = "ada.settings.exported";

/// Every settings write, for the registration in the NSH host and the shell's dispatch.
pub const COMMANDS: [&str; 3] = [SETTINGS_SAVE, SETTINGS_RESET, SETTINGS_IMPORT];

pub fn is_command(action: &str) -> bool {
    COMMANDS.contains(&action)
}

/// Whether a write replaces the document the shell's appearance is read from (`theme`, `language`,
/// `uiFont`, `terminalFont`, `monoFont`, `cornerRadius`, `uiFontSize`).
pub fn replaces_document(action: &str) -> bool {
    is_command(action)
}

/// A settings document larger than this is refused rather than stored.
const MAX_DOCUMENT_BYTES: usize = 1 << 20;

/// An import file larger than this is not read at all (an exported document is kilobytes).
const MAX_IMPORT_BYTES: usize = 8 << 20;

pub const THEMES: [(&str, &str); 11] = [
    ("night-owl", "Night Owl"),
    ("night-owl-light", "Night Owl Light"),
    ("one-dark-pro", "One Dark Pro"),
    ("dracula", "Dracula"),
    ("github-dark", "GitHub Dark"),
    ("github-light", "GitHub Light"),
    ("solarized-dark", "Solarized Dark"),
    ("solarized-light", "Solarized Light"),
    ("tokyo-night", "Tokyo Night"),
    ("catppuccin-mocha", "Catppuccin Mocha"),
    ("vitesse-dark", "Vitesse Dark"),
];

/// Interface languages with their writing direction (legacy `LANGUAGES`).
pub const LANGUAGES: [(&str, &str, &str); 14] = [
    ("en", "English", "ltr"),
    ("es", "Español", "ltr"),
    ("ca", "Català", "ltr"),
    ("fr", "Français", "ltr"),
    ("pt", "Português", "ltr"),
    ("de", "Deutsch", "ltr"),
    ("it", "Italiano", "ltr"),
    ("zh", "中文", "ltr"),
    ("ja", "日本語", "ltr"),
    ("ko", "한국어", "ltr"),
    ("ar", "العربية", "rtl"),
    ("uk", "Українська", "ltr"),
    ("ru", "Русский", "ltr"),
    ("hi", "हिन्दी", "ltr"),
];

pub const UI_FONT_SIZES: [i64; 3] = [14, 16, 18];
/// Interface families Settings offers: `system` first, then the non-monospaced families installed
/// in the OS.
pub fn ui_fonts() -> &'static [String] {
    &crate::fonts::font_catalog().ui
}
/// Terminal families Settings offers: `system`, then the embedded Meslo (`meslo`), then the
/// monospaced families installed in the OS.
pub fn terminal_fonts() -> &'static [String] {
    &crate::fonts::font_catalog().mono
}
/// Legacy monospace setting kept for compatibility (`terminalFont` supersedes it).
pub const MONO_FONTS: [&str; 5] = ["cascadia", "jetbrains", "fira", "ibm", "system"];
pub const DENSITIES: [&str; 2] = ["comfortable", "compact"];
pub const UPDATE_CHANNELS: [&str; 1] = ["beta"];
/// Code Mode sandbox backends actually implemented on this build's OS: Bubblewrap on Linux,
/// `sandbox-exec` on macOS, AppContainer confinement on Windows (`container` and `microvm` are
/// retired).
#[cfg(target_os = "linux")]
pub const CODE_SANDBOXES: &[&str] = &["bwrap"];
#[cfg(target_os = "macos")]
pub const CODE_SANDBOXES: &[&str] = &["sandbox-exec"];
#[cfg(windows)]
pub const CODE_SANDBOXES: &[&str] = &["appcontainer"];
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub const CODE_SANDBOXES: &[&str] = &[];

/// Code Mode sandbox backends implemented for `os`.
pub fn code_sandboxes_for(os: TargetOs) -> &'static [&'static str] {
    match os {
        TargetOs::Linux => &["bwrap"],
        TargetOs::MacOs => &["sandbox-exec"],
        TargetOs::Windows => &["appcontainer"],
        TargetOs::Other => &[],
    }
}

/// Code Mode sandbox backends implemented on this build's OS.
pub fn code_sandboxes() -> &'static [&'static str] {
    code_sandboxes_for(TargetOs::current())
}

/// The default `codeSandbox` for `os`: the real OS backend, empty where none exists.
pub fn default_code_sandbox_for(os: TargetOs) -> &'static str {
    code_sandboxes_for(os).first().copied().unwrap_or("")
}

/// The default `codeSandbox` on this build's OS.
pub fn default_code_sandbox() -> &'static str {
    default_code_sandbox_for(TargetOs::current())
}

/// Honest capability reason for snapshots and diagnostics.
pub fn code_sandbox_reason() -> &'static str {
    match TargetOs::current() {
        TargetOs::Linux => "Code Mode sandbox uses Bubblewrap (bwrap)",
        TargetOs::MacOs => "Code Mode sandbox uses sandbox-exec (seatbelt)",
        TargetOs::Windows => {
            "Code Mode sandbox uses Windows AppContainer confinement (job object and per-run ACLs)"
        }
        TargetOs::Other => "Code Mode sandbox is unavailable on this platform (no OS sandbox backend)",
    }
}

/// Migrates retired `container`/`microvm` values (and normalises the value) to what `os` really
/// supports: the real OS backend, empty where none exists.
fn migrate_code_sandbox_for(os: TargetOs, value: &str) -> String {
    let _ = value;
    default_code_sandbox_for(os).to_owned()
}

/// Normalises `doc.specialistRuntime`: anything outside the roster becomes the `default` sentinel
/// (orchestrator/local via API), so an old or hand-edited value never blocks the specialist step.
fn normalize_specialist_runtime(doc: &mut Map<String, Value>) {
    let Some(value) = doc.get("specialistRuntime").and_then(Value::as_str) else {
        return;
    };
    let normalized = match ada_domain::SpecialistRuntime::parse(value.trim()) {
        Ok(runtime) => runtime.as_str(),
        Err(_) => ada_domain::SpecialistRuntime::Default.as_str(),
    };
    if normalized != value {
        doc.insert("specialistRuntime".into(), json!(normalized));
    }
}

/// Normalises `doc.uiFont` and `doc.terminalFont`: safe family names stay, legacy ids migrate to
/// their real family when it is installed (or to `system`), and unsafe stored values become
/// `system`; an old document without `terminalFont` inherits its migrated legacy `monoFont`.
fn sanitize_fonts(doc: &mut Map<String, Value>) {
    if let Some(value) = doc.get("uiFont") {
        let normalized = crate::fonts::normalize_ui_font(value.as_str().unwrap_or(""));
        if value.as_str() != Some(normalized.as_str()) {
            doc.insert("uiFont".into(), json!(normalized));
        }
    }
    match doc.get("terminalFont") {
        Some(value) => {
            let normalized = crate::fonts::normalize_terminal_font(value.as_str().unwrap_or(""));
            if value.as_str() != Some(normalized.as_str()) {
                doc.insert("terminalFont".into(), json!(normalized));
            }
        }
        None => {
            if let Some(legacy) = doc.get("monoFont").and_then(Value::as_str) {
                let normalized = crate::fonts::normalize_terminal_font(legacy);
                doc.insert("terminalFont".into(), json!(normalized));
            }
        }
    }
}

/// An old client (or imported document) that only names `monoFont` moves its value to the new
/// `terminalFont` setting (migrated) when the patch does not choose one.
fn migrate_font_patch(patch: &mut Value) {
    let Some(object) = patch.as_object_mut() else {
        return;
    };
    if object.contains_key("terminalFont") {
        return;
    }
    if let Some(legacy) = object.get("monoFont").and_then(Value::as_str)
        && MONO_FONTS.contains(&legacy)
    {
        let migrated = crate::fonts::normalize_terminal_font(legacy);
        object.insert("terminalFont".into(), json!(migrated));
    }
}

/// Normalises legacy `permissionDefaultMode`/`permissionMode` values: `ask` becomes `safety`.
fn normalize_permission_mode(doc: &mut Map<String, Value>) {
    for key in ["permissionDefaultMode", "permissionMode"] {
        if doc.get(key).and_then(Value::as_str).map(str::trim) == Some("ask") {
            doc.insert(key.into(), json!("safety"));
        }
    }
}

/// Normalises `updateChannel`: Stable is retired, so any stored value other than Beta reads Beta.
fn normalize_update_channel(doc: &mut Map<String, Value>) {
    if doc.contains_key("updateChannel") {
        doc.insert("updateChannel".into(), json!("beta"));
    }
}

/// Normalises `doc.codeSandbox` in place through the platform migration.
fn sanitize_code_sandbox(doc: &mut Map<String, Value>) {
    let Some(value) = doc.get("codeSandbox").and_then(Value::as_str) else {
        return;
    };
    let migrated = migrate_code_sandbox_for(TargetOs::current(), value);
    doc.insert("codeSandbox".into(), json!(migrated));
}
pub const FOLLOW_UPS: [&str; 2] = ["steer", "queue"];
pub const RETENTION_ACTIONS: [&str; 2] = ["archive", "delete"];
pub const CORNER_RADIUS_MAX: i64 = 16;
pub const DEFAULT_CORNER_RADIUS: i64 = 12;
/// Legacy `defaults.ts`: the window opens maximized when nothing says otherwise.
pub const START_MAXIMIZED_DEFAULT: bool = true;

/// Providers whose budgets the defaults and Settings carry: the built-in identity catalog.
fn budget_providers() -> Vec<&'static str> {
    ada_llm::catalog().iter().map(|preset| preset.id).collect()
}

/// The legacy `DEFAULT_SETTINGS`, in the legacy order. `provider` starts at the first built-in
/// provider identity and `model` starts empty: no concrete model is hardcoded, it comes from the
/// runtime model catalog or the saved selection.
pub fn defaults() -> Value {
    let preset = ada_llm::default();
    let media = |url: &str| json!({
        "url": url, "model": "", "enabled": false, "startOnDemand": true,
        "idleStopMinutes": crate::engine_lifecycle::DEFAULT_IDLE_MINUTES,
    });
    let budgets: Map<String, Value> = budget_providers()
        .into_iter()
        .map(|id| (id.to_owned(), json!(0)))
        .collect();
    let entries: Vec<(&str, Value)> = vec![
        ("provider", json!(preset.id)),
        ("customProviders", json!([])),
        ("customProviderName", json!("OpenAI-compatible")),
        ("baseUrl", json!("")),
        ("baseUrls", json!({})),
        // No concrete default model: it is chosen from the runtime model catalog.
        ("model", json!("")),
        ("orchestratorChain", json!([])),
        ("orchestratorRotate", json!(false)),
        ("timeoutMinutes", json!(20)),
        ("startMaximized", json!(START_MAXIMIZED_DEFAULT)),
        // Not the legacy default (`true`): this port closes with the window until the panel menu
        // is verified on the user's desktop. The Settings switch turns it back on.
        ("closeToTray", json!(false)),
        ("uiFontSize", json!(16)),
        ("uiFont", json!("system")),
        ("monoFont", json!("cascadia")),
        ("terminalFont", json!("system")),
        ("density", json!("comfortable")),
        ("cornerRadius", json!(DEFAULT_CORNER_RADIUS)),
        ("uiAnimations", json!(true)),
        ("enterToSend", json!(true)),
        ("autoFollowStreaming", json!(true)),
        ("showReasoning", json!(true)),
        ("wideChat", json!(false)),
        ("wrapCodeLines", json!(false)),
        ("alwaysShowScrollbars", json!(false)),
        ("collapseLongUserMessages", json!(false)),
        ("spellCheck", json!(true)),
        ("showTimestamps", json!(true)),
        ("delegationsOpen", json!(true)),
        ("interactiveReplies", json!(false)),
        ("codeMode", json!(false)),
        ("codeSandbox", json!(default_code_sandbox())),
        ("largePasteAsFile", json!(true)),
        ("experienceOptIn", json!(false)),
        ("autoRecap", json!(false)),
        ("goalTemplates", json!([])),
        ("hiddenModels", json!([])),
        ("modelFavorites", json!([])),
        ("modelRecents", json!([])),
        ("providerOrder", json!([])),
        (
            "builderDefaults",
            json!({ "mode": "deep", "backend": "auto", "rounds": 2, "generateAssets": false }),
        ),
        ("followUpBehavior", json!("steer")),
        ("confirmDelete", json!(true)),
        ("retentionAction", json!("delete")),
        ("quietHoursEnabled", json!(false)),
        ("quietHoursStart", json!("22:00")),
        ("quietHoursEnd", json!("08:00")),
        ("nativeNotifications", json!(false)),
        ("notifyOnCompletion", json!(true)),
        ("notifyOnError", json!(true)),
        ("notifyOnQuestion", json!(true)),
        ("sessionRetentionDays", json!(30)),
        ("autoDeleteEnabled", json!(false)),
        ("updateChannel", json!("beta")),
        ("orchestratorEffort", json!("default")),
        ("specialistEffort", json!("default")),
        // Default = orchestrator/local provider via API (no CLI or login required).
        ("specialistRuntime", json!("default")),
        ("specialistModel", json!("")),
        ("specialistChain", json!([])),
        ("specialistRotate", json!(true)),
        ("jevEnabled", json!(true)),
        ("jevProvider", json!("auto")),
        ("jevFreeModel", json!("")),
        ("freeModeEnabled", json!(false)),
        (
            "freeChainOrder",
            json!(["primary", "openrouter-free", "local"]),
        ),
        ("freeChainDisabled", json!([])),
        ("goalAutoContinue", json!(true)),
        ("goalMaxTurns", json!(20)),
        ("maxToolIterations", json!(0)),
        ("smallModelProvider", json!("")),
        ("smallModel", json!("")),
        ("permissionDefaultMode", json!("safety")),
        ("permissionShieldStates", json!(3)),
        ("localBoostEnabled", json!(false)),
        (
            "mediaEngines",
            json!({
                "comfyui": media("http://127.0.0.1:8188"),
                "piper": media("http://127.0.0.1:5000"),
                "whisper": media("http://127.0.0.1:9000"),
            }),
        ),
        ("mediaWorkflows", json!([])),
        ("localEndpoint", json!("")),
        ("localModel", json!("")),
        ("localR2Path", json!("r2")),
        ("approvalTimeoutMinutes", json!(30)),
        ("questionTimeoutMinutes", json!(10)),
        ("budgetMonthlyUsd", json!(0)),
        ("budgetTaskUsd", json!(0)),
        ("budgetProviderUsd", Value::Object(budgets)),
        ("budgetWarnPercent", json!(80)),
        ("templates", json!([])),
        ("templateFavorites", json!([])),
        ("theme", json!("night-owl")),
        ("language", json!("system")),
        ("pluginRegistryUrl", json!("")),
        ("pluginTrustedKey", json!("")),
        ("scultaMcpPath", json!("")),
        ("setupCompleted", json!(false)),
        ("orchestratorSkipped", json!(false)),
        ("integrations", json!({})),
    ];
    Value::Object(
        entries
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

/// Every known top-level field, as the `&'static str` an error can name.
pub fn known_fields() -> Vec<&'static str> {
    FIELDS.to_vec()
}

const FIELDS: &[&str] = &[
    "provider",
    "customProviders",
    "customProviderName",
    "baseUrl",
    "baseUrls",
    "model",
    "orchestratorChain",
    "orchestratorRotate",
    "timeoutMinutes",
    "startMaximized",
    "closeToTray",
    "uiFontSize",
    "uiFont",
    "monoFont",
    "terminalFont",
    "density",
    "cornerRadius",
    "uiAnimations",
    "enterToSend",
    "autoFollowStreaming",
    "showReasoning",
    "wideChat",
    "wrapCodeLines",
    "alwaysShowScrollbars",
    "collapseLongUserMessages",
    "spellCheck",
    "showTimestamps",
    "delegationsOpen",
    "interactiveReplies",
    "codeMode",
    "codeSandbox",
    "largePasteAsFile",
    "experienceOptIn",
    "autoRecap",
    "goalTemplates",
    "hiddenModels",
    "modelFavorites",
    "modelRecents",
    "providerOrder",
    "builderDefaults",
    "followUpBehavior",
    "confirmDelete",
    "retentionAction",
    "quietHoursEnabled",
    "quietHoursStart",
    "quietHoursEnd",
    "nativeNotifications",
    "notifyOnCompletion",
    "notifyOnError",
    "notifyOnQuestion",
    "sessionRetentionDays",
    "autoDeleteEnabled",
    "updateChannel",
    "orchestratorEffort",
    "specialistEffort",
    "specialistRuntime",
    "specialistModel",
    "specialistChain",
    "specialistRotate",
    "jevEnabled",
    "jevProvider",
    "jevFreeModel",
    "freeModeEnabled",
    "freeChainOrder",
    "freeChainDisabled",
    "goalAutoContinue",
    "goalMaxTurns",
    "maxToolIterations",
    "smallModelProvider",
    "smallModel",
    "permissionDefaultMode",
    "permissionShieldStates",
    "localBoostEnabled",
    "mediaEngines",
    "mediaWorkflows",
    "localEndpoint",
    "localModel",
    "localR2Path",
    "approvalTimeoutMinutes",
    "questionTimeoutMinutes",
    "budgetMonthlyUsd",
    "budgetTaskUsd",
    "budgetProviderUsd",
    "budgetWarnPercent",
    "templates",
    "templateFavorites",
    "theme",
    "language",
    "pluginRegistryUrl",
    "pluginTrustedKey",
    "scultaMcpPath",
    "setupCompleted",
    "orchestratorSkipped",
    "integrations",
];

/// Local-engine keys removed from the settings contract. An old document that still carries them
/// loads without error (they are ignored) and a save never writes them back.
const OBSOLETE_FIELDS: &[&str] = &[
    "localEngine",
    "localBaseUrl",
    "localAutoStart",
    "localIdleUnload",
    "localModelPath",
    "localModelsPath",
    "localContext",
    "localContexts",
    "localConfigPath",
    "localLaunchCommand",
    "localLaunchArgs",
    "localLaunchCwd",
    "localLaunchEnv",
    "localHealthPath",
    "engineProfiles",
    "engineRolePolicy",
];

/// Drops the keys of the retired local-engine contract from a settings object.
fn strip_obsolete(doc: &mut Map<String, Value>) {
    for field in OBSOLETE_FIELDS {
        doc.remove(*field);
    }
}

/// Drops legacy custom-provider facts that are no longer part of the contract: entries whose id
/// matches a built-in provider (ignored as custom providers) and `customProviders[].efforts`
/// (provider-wide effort lists are retired).
fn normalize_custom_providers(doc: &mut Map<String, Value>) {
    let Some(entries) = doc.get_mut("customProviders").and_then(Value::as_array_mut) else {
        return;
    };
    entries.retain(|entry| {
        let raw = entry.get("id").and_then(Value::as_str).unwrap_or("").trim();
        !raw.is_empty()
            && raw != "custom:"
            && !crate::providers::custom_id_matches_builtin(raw)
    });
    for entry in entries {
        if let Some(object) = entry.as_object_mut() {
            object.remove("efforts");
        }
    }
}

/// Fills what `stored` lacks from `base`, recursively through objects that have defaults of
/// their own. Anything `stored` has that `base` does not (unknown fields) is left as it is.
fn fill(stored: &mut Map<String, Value>, base: &Map<String, Value>) {
    for (key, default) in base {
        match (stored.get_mut(key), default) {
            (None, _) => {
                stored.insert(key.clone(), default.clone());
            }
            (Some(Value::Object(inner)), Value::Object(defaults)) if !defaults.is_empty() => {
                fill(inner, defaults);
            }
            _ => {}
        }
    }
}

/// A stored document over the defaults.
pub fn merge(stored: Map<String, Value>) -> Map<String, Value> {
    let mut doc = stored;
    strip_obsolete(&mut doc);
    sanitize_builder_defaults(&mut doc);
    sanitize_code_sandbox(&mut doc);
    sanitize_fonts(&mut doc);
    normalize_permission_mode(&mut doc);
    normalize_update_channel(&mut doc);
    if let Value::Object(base) = defaults() {
        fill(&mut doc, &base);
    }
    normalize_specialist_runtime(&mut doc);
    doc
}

/// Removes the retired external-binary keys an old settings document may still carry.
fn sanitize_builder_defaults(doc: &mut Map<String, Value>) {
    if let Some(defaults) = doc.get_mut("builderDefaults").and_then(Value::as_object_mut) {
        defaults.remove("binaryPath");
        defaults.remove("binarySha256");
        defaults.remove("binaryToken");
    }
}

/// What was stored, and how it read.
pub struct Loaded {
    pub doc: Map<String, Value>,
    /// A row exists under `app.settings`. False means "defaults, nothing saved yet".
    pub stored: bool,
    /// The row exists but is not a JSON object: defaults are shown and the row is left alone
    /// until the person saves.
    pub notice: Option<String>,
}

pub fn load(store: &Store) -> Result<Loaded, CommandError> {
    load_document(store)
}

/// Stores `settings.builderDefaults.backend` as the stable agent id (or `auto`) without touching
/// the rest of the stored document.
pub fn set_builder_backend(store: &Store, backend: &str, now_ms: i64) -> Result<(), CommandError> {
    let mut doc = match store.settings().get(SETTINGS_KEY)? {
        Some(text) => match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(mut map)) => {
                strip_obsolete(&mut map);
                sanitize_builder_defaults(&mut map);
                sanitize_code_sandbox(&mut map);
                normalize_permission_mode(&mut map);
                normalize_update_channel(&mut map);
                normalize_specialist_runtime(&mut map);
                map
            }
            _ => {
                return Err(CommandError::Rejected(format!(
                    "the stored {SETTINGS_KEY} is not a JSON object"
                )));
            }
        },
        None => Map::new(),
    };
    if !doc.get("builderDefaults").is_some_and(Value::is_object) {
        doc.insert("builderDefaults".into(), json!({}));
    }
    let defaults = doc
        .get_mut("builderDefaults")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| CommandError::Rejected("builderDefaults must be an object".into()))?;
    defaults.insert("backend".into(), json!(backend));
    let text = serde_json::to_string(&Value::Object(doc))
        .map_err(|error| CommandError::Rejected(format!("cannot encode the settings: {error}")))?;
    store.settings().set(SETTINGS_KEY, &text, now_ms)?;
    Ok(())
}

fn load_document(store: &Store) -> Result<Loaded, CommandError> {
    let fresh = |stored, notice| Loaded {
        doc: match defaults() {
            Value::Object(map) => map,
            _ => Map::new(),
        },
        stored,
        notice,
    };
    let Some(text) = store.settings().get(SETTINGS_KEY)? else {
        return Ok(fresh(false, None));
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(map)) => Ok(Loaded {
            doc: merge(map),
            stored: true,
            notice: None,
        }),
        _ => Ok(fresh(
            true,
            Some(format!(
                "Settings: the stored {SETTINGS_KEY} is not a JSON object; showing defaults until settings are saved."
            )),
        )),
    }
}

/// The document the views see: the stored one with the provider backend's selection written
/// into `provider` and `model`.
pub fn effective(doc: &Map<String, Value>, selection: &ProviderSelection) -> Value {
    let mut out = doc.clone();
    sanitize_code_sandbox(&mut out);
    sanitize_fonts(&mut out);
    normalize_permission_mode(&mut out);
    normalize_update_channel(&mut out);
    normalize_specialist_runtime(&mut out);
    out.insert("provider".into(), json!(selection.provider));
    out.insert("model".into(), json!(selection.model));
    if selection.provider == "local" && !selection.model.trim().is_empty() {
        out.insert("localModel".into(), json!(selection.model.trim()));
    }
    Value::Object(out)
}

/// `startMaximized` from a settings document. A missing or non-boolean value takes the legacy
/// default, the way [`merge`] would have filled it; the window reads this once at start-up
/// (legacy `index.ts:203`).
pub fn start_maximized(doc: &Value) -> bool {
    doc.get("startMaximized")
        .and_then(Value::as_bool)
        .unwrap_or(START_MAXIMIZED_DEFAULT)
}

/// The permission mode a new task answers gated calls with when the create names none: the stored
/// `permissionDefaultMode`, falling back to the domain default when the document holds something
/// the setting does not allow (legacy `core.ts:973`, `input.permissionMode ?? s.permissionDefaultMode`).
pub fn permission_default(doc: &Map<String, Value>) -> ada_domain::PermissionMode {
    doc.get("permissionDefaultMode")
        .and_then(Value::as_str)
        .and_then(|mode| ada_domain::PermissionMode::parse_effective(mode.trim()).ok())
        .unwrap_or_default()
        .effective()
}

/// Zero leaves the model/tool iteration limit at the default budget for every provider.
pub(crate) fn max_tool_iterations(doc: &Value) -> u32 {
    doc.get("maxToolIterations")
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
        .filter(|&value| value != 0)
        .unwrap_or(256)
}

fn input_error(field: &'static str, message: impl Into<String>) -> CommandError {
    CommandError::Input {
        field,
        message: message.into(),
    }
}

fn is_time(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 5
        && bytes[2] == b':'
        && text[..2].parse::<u8>().is_ok_and(|h| h < 24)
        && text[3..].parse::<u8>().is_ok_and(|m| m < 60)
        && bytes[..2].iter().chain(&bytes[3..]).all(u8::is_ascii_digit)
}

fn int_in(field: &'static str, value: &Value, min: i64, max: i64) -> Result<(), CommandError> {
    match value.as_i64() {
        Some(n) if (min..=max).contains(&n) => Ok(()),
        _ => Err(input_error(
            field,
            format!("{field} must be a whole number from {min} to {max}"),
        )),
    }
}

fn one_of(field: &'static str, value: &Value, allowed: &[&str]) -> Result<(), CommandError> {
    match value.as_str() {
        Some(text) if allowed.contains(&text) => Ok(()),
        _ => Err(input_error(
            field,
            format!("{field} must be one of: {}", allowed.join(", ")),
        )),
    }
}

/// `uiFont`/`terminalFont`: `system` (and `meslo` for the terminal) or a safe family name. A
/// family does not need to be in the current catalogue: it may be installed later.
fn validate_font(field: &'static str, value: &Value, terminal: bool) -> Result<(), CommandError> {
    let valid = match value.as_str() {
        Some(text) if terminal => crate::fonts::is_valid_terminal_font(text),
        Some(text) => crate::fonts::is_valid_ui_font(text),
        None => false,
    };
    if valid {
        Ok(())
    } else if terminal {
        Err(input_error(
            field,
            "terminalFont must be system, meslo or a font family name up to 100 characters without control characters",
        ))
    } else {
        Err(input_error(
            field,
            "uiFont must be system or a font family name up to 100 characters without control characters",
        ))
    }
}

fn money(field: &'static str, value: &Value) -> Result<(), CommandError> {
    match value.as_f64() {
        Some(n) if n.is_finite() && (0.0..=1e9).contains(&n) => Ok(()),
        _ => Err(input_error(
            field,
            format!("{field} must be an amount of 0 or more"),
        )),
    }
}

fn same_kind(a: &Value, b: &Value) -> bool {
    matches!(
        (a, b),
        (Value::Bool(_), Value::Bool(_))
            | (Value::Number(_), Value::Number(_))
            | (Value::String(_), Value::String(_))
            | (Value::Array(_), Value::Array(_))
            | (Value::Object(_), Value::Object(_))
    )
}


fn validate_field_with_catalog(
    field: &'static str,
    value: &Value,
    default: &Value,
    doc: &Map<String, Value>,
    catalog: Option<&crate::models::ModelCatalog>,
) -> Result<(), CommandError> {
    if !same_kind(value, default) {
        return Err(input_error(
            field,
            format!(
                "{field} has the wrong type; expected {}",
                kind_name(default)
            ),
        ));
    }
    match field {
        // Explicit First Run omission mark: a boolean accepted by settings saves; the shell
        // trusts it only in `ada.setup.complete` with the wizard's other mandatory steps.
        "orchestratorSkipped" => Ok(()),
        "theme" => one_of(
            field,
            value,
            &THEMES.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        ),
        "language" => {
            let mut allowed: Vec<&str> = vec!["system"];
            allowed.extend(LANGUAGES.iter().map(|(code, _, _)| *code));
            one_of(field, value, &allowed)
        }
        "uiFontSize" => match value.as_i64() {
            Some(n) if UI_FONT_SIZES.contains(&n) => Ok(()),
            _ => Err(input_error(field, "uiFontSize must be 14, 16 or 18")),
        },
        "uiFont" => validate_font(field, value, false),
        "monoFont" => one_of(field, value, &MONO_FONTS),
        "terminalFont" => validate_font(field, value, true),
        "density" => one_of(field, value, &DENSITIES),
        "cornerRadius" => int_in(field, value, 0, CORNER_RADIUS_MAX),
        "codeSandbox" => {
            let allowed = code_sandboxes();
            match value.as_str() {
                Some(text) if allowed.contains(&text) => Ok(()),
                // Stored values from older builds are accepted and migrated on write.
                Some("container" | "microvm") => Ok(()),
                Some("") if allowed.is_empty() => Ok(()),
                _ if allowed.is_empty() => Err(input_error(
                    field,
                    "codeSandbox is unavailable on this platform (no OS sandbox backend)",
                )),
                _ => Err(input_error(
                    field,
                    format!("codeSandbox must be one of: {}", allowed.join(", ")),
                )),
            }
        }
        "followUpBehavior" => one_of(field, value, &FOLLOW_UPS),
        "retentionAction" => one_of(field, value, &RETENTION_ACTIONS),
        "updateChannel" => match value.as_str() {
            // The old Stable channel is retired; stored/imported values are accepted and
            // normalised to Beta on write.
            Some("beta" | "stable") => Ok(()),
            _ => one_of(field, value, &UPDATE_CHANNELS),
        },
        "permissionDefaultMode" => match value.as_str() {
            // Legacy alias: accepted and normalised to `safety` on write.
            Some("ask") => Ok(()),
            _ => one_of(
                field,
                value,
                &ada_domain::PermissionMode::EFFECTIVE
                    .iter()
                    .map(|mode| mode.as_str())
                    .collect::<Vec<_>>(),
            ),
        },
        "permissionShieldStates" => match value.as_i64() {
            Some(2 | 3) => Ok(()),
            _ => Err(input_error(field, "permissionShieldStates must be 2 or 3")),
        },
        "timeoutMinutes" => int_in(field, value, 1, 240),
        "orchestratorChain" | "specialistChain" => {
            crate::workspace::validate_chain_in(field, value, Some(doc), catalog)
        }
        "orchestratorEffort" => one_of(
            field,
            value,
            &ada_domain::OrchestratorEffort::ALL
                .iter()
                .map(|e| e.as_str())
                .collect::<Vec<_>>(),
        ),
        "specialistEffort" => one_of(
            field,
            value,
            &ada_domain::SpecialistEffort::ALL
                .iter()
                .map(|e| e.as_str())
                .collect::<Vec<_>>(),
        ),
        "jevProvider" => one_of(
            field,
            value,
            &["auto", "commandcode", "freellmapi", "openrouter"],
        ),
        "jevFreeModel" => match value.as_str() {
            Some(s) if s.trim().is_empty() || s.len() <= 200 => Ok(()),
            _ => Err(input_error(field, "jevFreeModel is too long")),
        },
        "specialistRuntime" => one_of(
            field,
            value,
            &ada_domain::SpecialistRuntime::ALL
                .iter()
                .map(|r| r.as_str())
                .collect::<Vec<_>>(),
        ),
        "providerOrder" | "hiddenModels" | "modelFavorites" | "modelRecents" => {
            if value
                .as_array()
                .is_some_and(|a| a.iter().all(|v| v.as_str().is_some_and(|s| s.len() <= 400)))
            {
                Ok(())
            } else {
                Err(input_error(field, "expected a list of strings"))
            }
        }
        "goalMaxTurns" => int_in(field, value, 1, 200),
        "maxToolIterations" => int_in(field, value, 0, i64::from(u32::MAX)),
        "approvalTimeoutMinutes" | "questionTimeoutMinutes" => int_in(field, value, 1, 1440),
        "sessionRetentionDays" => int_in(field, value, 0, 3650),
        "budgetWarnPercent" => int_in(field, value, 1, 100),
        "budgetMonthlyUsd" | "budgetTaskUsd" => money(field, value),
        "budgetProviderUsd" => {
            for amount in value.as_object().into_iter().flat_map(Map::values) {
                money(field, amount)?;
            }
            Ok(())
        }
        "quietHoursStart" | "quietHoursEnd" => match value.as_str() {
            Some(text) if is_time(text) => Ok(()),
            _ => Err(input_error(
                field,
                format!("{field} must be a time as HH:MM"),
            )),
        },
        "smallModelProvider" => match value.as_str() {
            Some("") => Ok(()),
            Some(id) if crate::providers::resolve_doc(doc, id).is_some() => Ok(()),
            _ => Err(input_error(
                field,
                "smallModelProvider must be empty or a known provider",
            )),
        },
        "mediaEngines" => {
            for id in crate::assets::Engine::ALL.map(crate::assets::Engine::as_str) {
                let entry = &value[id];
                if let Some(minutes) = entry.get("idleStopMinutes") {
                    int_in("idleStopMinutes", minutes, 1, crate::engine_lifecycle::MAX_IDLE_MINUTES as i64)?;
                }
                if entry.get("startOnDemand").is_some_and(|value| !value.is_boolean()) {
                    return Err(input_error(field, "startOnDemand must be a boolean"));
                }
            }
            Ok(())
        }
        "pluginRegistryUrl" => match value.as_str() {
            Some(text)
                if text.trim().chars().count() <= 4000 && crate::plugins::is_registry_url(text) =>
            {
                Ok(())
            }
            _ => Err(input_error(
                field,
                "pluginRegistryUrl must be empty or an http(s) or file URL of at most 4000 characters",
            )),
        },
        "pluginTrustedKey" => match value.as_str() {
            Some(text) if text.trim().chars().count() <= 4000 => Ok(()),
            _ => Err(input_error(
                field,
                "pluginTrustedKey is too long (4000 characters at most)",
            )),
        },
        "scultaMcpPath" => match value.as_str() {
            Some(text)
                if text.trim().is_empty()
                    || (text.chars().count() <= 4096
                        && !text.chars().any(char::is_control)
                        && Path::new(text.trim()).is_absolute()) =>
            {
                Ok(())
            }
            _ => Err(input_error(
                field,
                "scultaMcpPath must be empty or an absolute path to sculta-mcp of at most 4096 characters",
            )),
        },
        "customProviders" => {
            if value.as_array().is_some_and(|entries| {
                entries.iter().any(|entry| {
                    entry
                        .get("id")
                        .and_then(Value::as_str)
                        .is_some_and(crate::providers::custom_id_matches_builtin)
                })
            }) {
                return Err(input_error(
                    "customProviders",
                    "a custom provider id must not match a built-in provider id",
                ));
            }
            Ok(())
        }
        "smallModel" | "customProviderName" => match value.as_str() {
            Some(text) if text.chars().count() <= 200 => Ok(()),
            _ => Err(input_error(
                field,
                format!("{field} is too long (200 characters at most)"),
            )),
        },
        "localEndpoint" => match value.as_str() {
            Some(text) if text.trim().is_empty() || crate::assets::is_local_endpoint(text) => {
                Ok(())
            }
            _ => Err(input_error(
                field,
                format!("{field} must be empty or a local/private http(s) endpoint"),
            )),
        },
        "localModel" | "localR2Path" => match value.as_str() {
            Some(text) if text.chars().count() <= 4096 => Ok(()),
            _ => Err(input_error(
                field,
                format!("{field} is too long (4096 characters at most)"),
            )),
        },
        _ => Ok(()),
    }
}

fn kind_name(value: &Value) -> &'static str {
    match value {
        Value::Bool(_) => "true or false",
        Value::Number(_) => "a number",
        Value::String(_) => "text",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
        Value::Null => "a value",
    }
}

/// Validates a post: an object whose known fields have the type of their default and the range
/// the General group allows. Unknown fields pass. This wrapper carries no model catalog; the shell
/// uses [`validate_with_catalog`] so chain validation sees the runtime catalog free flags.
pub fn validate(input: &Value, selection: &ProviderSelection) -> Result<(), CommandError> {
    validate_with_catalog(input, selection, None)
}

pub fn validate_with_catalog(
    input: &Value,
    selection: &ProviderSelection,
    catalog: Option<&crate::models::ModelCatalog>,
) -> Result<(), CommandError> {
    let Some(object) = input.as_object() else {
        return Err(CommandError::Malformed(
            "the settings must be a JSON object".into(),
        ));
    };
    if input.to_string().len() > MAX_DOCUMENT_BYTES {
        return Err(CommandError::Rejected(
            "the settings document is too large to store".into(),
        ));
    }
    let Value::Object(base) = defaults() else {
        unreachable!("defaults() is an object");
    };
    for &field in FIELDS {
        let Some(value) = object.get(field) else {
            continue;
        };
        validate_field_with_catalog(field, value, &base[field], object, catalog)?;
    }
    let mirror = |field: &'static str, current: &str| match object.get(field) {
        Some(Value::String(text)) if text != current => Err(input_error(
            field,
            format!("{field} is changed from Models, not from the settings document"),
        )),
        _ => Ok(()),
    };
    if let Some(first) = input["orchestratorChain"]
        .as_array()
        .and_then(|a| a.first())
    {
        let p = first["provider"].as_str().unwrap_or("");
        if first.get("runtime").is_none()
            && crate::providers::resolve_doc(object, p).is_none()
        {
            return Err(input_error("provider", "unknown provider"));
        }
    } else {
        mirror("provider", &selection.provider)?;
        mirror("model", &selection.model)?;
    }
    if let Some(catalog) = catalog {
        let provider = object
            .get("provider")
            .and_then(Value::as_str)
            .unwrap_or(&selection.provider);
        let model = object
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or(&selection.model);
        if !provider.trim().is_empty()
            && !model.trim().is_empty()
            && let Some(refusal) = crate::providers::pair_refusal(provider, model, catalog)
        {
            return Err(input_error("model", refusal));
        }
    }
    Ok(())
}

/// Objects merge key by key (so a nested field the post does not mention survives), everything
/// else, arrays included, is replaced by the post.
fn deep_merge(into: &mut Value, patch: &Value) {
    match (into, patch) {
        (Value::Object(target), Value::Object(source)) => {
            for (key, value) in source {
                match target.get_mut(key) {
                    Some(existing) => deep_merge(existing, value),
                    None => {
                        target.insert(key.clone(), value.clone());
                    }
                }
            }
        }
        (slot, value) => *slot = value.clone(),
    }
}

/// Merges a patch over the stored document, validates what the merge produced and writes the
/// document once. `action` is what the answer names.
fn write(
    store: &Store,
    env: &Env<'_>,
    selection: &ProviderSelection,
    input: Value,
    action: &'static str,
    catalog: Option<&crate::models::ModelCatalog>,
) -> Result<(Outcome, Map<String, Value>), CommandError> {
    let mut doc = effective(&load(store)?.doc, selection);
    let mut input = input;
    migrate_font_patch(&mut input);
    deep_merge(&mut doc, &input);
    // Local model selection is one fact: a `localModel` saved while the local provider is active
    // updates the runtime selection; an empty value keeps the active selection mirrored.
    if doc.get("provider").and_then(Value::as_str) == Some("local")
        && let Some(local_model) = input.get("localModel").and_then(Value::as_str)
    {
        let local_model = local_model.trim();
        if local_model.is_empty() {
            if selection.provider == "local" {
                doc["localModel"] = json!(selection.model);
            }
        } else {
            doc["model"] = json!(local_model);
        }
    }
    crate::workspace::sync(&mut doc, &input);
    crate::workspace::validate_primary_with_catalog(&doc, &input, catalog)?;
    if let Some(object) = doc.as_object_mut() {
        strip_obsolete(object);
        sanitize_builder_defaults(object);
        sanitize_code_sandbox(object);
        sanitize_fonts(object);
        normalize_permission_mode(object);
        normalize_update_channel(object);
        normalize_specialist_runtime(object);
        normalize_custom_providers(object);
    }
    let Value::Object(doc) = doc else {
        unreachable!("an object merged with an object stays an object");
    };
    let text = serde_json::to_string(&Value::Object(doc.clone()))
        .map_err(|error| CommandError::Rejected(format!("cannot encode the settings: {error}")))?;
    let provider = doc["provider"].as_str().unwrap_or(&selection.provider);
    let model = doc["model"].as_str().unwrap_or(&selection.model);
    let mut rows = vec![(SETTINGS_KEY, text.as_str())];
    if provider != selection.provider || model != selection.model {
        rows.push((ada_store::DEFAULT_PROVIDER_KEY, provider));
        rows.push((ada_store::DEFAULT_MODEL_KEY, model));
    }
    store.settings().set_many(&rows, env.now_ms)?;
    Ok((
        Outcome {
            action,
            id: SETTINGS_KEY.into(),
            label: "settings".into(),
            project_id: None,
            created_folder: None,
            path: None,
        },
        doc,
    ))
}

/// `ada.settings.save`: validates the post, merges it over the stored document and writes it.
/// Returns the document that was written (the views get it again in the next snapshot).
pub fn save(
    store: &Store,
    env: &Env<'_>,
    selection: &ProviderSelection,
    input: Value,
) -> Result<(Outcome, Map<String, Value>), CommandError> {
    save_with_catalog(store, env, selection, input, None)
}

/// [`save`] with the runtime model catalog for OpenCode free-model validation.
pub fn save_with_catalog(
    store: &Store,
    env: &Env<'_>,
    selection: &ProviderSelection,
    input: Value,
    catalog: Option<&crate::models::ModelCatalog>,
) -> Result<(Outcome, Map<String, Value>), CommandError> {
    validate_with_catalog(&input, selection, catalog)?;
    write(store, env, selection, input, SETTINGS_SAVE, catalog)
}

/// `ada.settings.reset`: the legacy `resetSettings`, `saveSettings(DEFAULT_SETTINGS)`. The document
/// goes through the same validation and write as a save. `provider` and `model` keep the provider
/// backend's selection instead of the shipped default: in this port the Models screen owns them,
/// and the document only mirrors them.
pub fn reset(
    store: &Store,
    env: &Env<'_>,
    selection: &ProviderSelection,
) -> Result<(Outcome, Map<String, Value>), CommandError> {
    reset_with_catalog(store, env, selection, None)
}

/// [`reset`] with the runtime model catalog for OpenCode free-model validation.
pub fn reset_with_catalog(
    store: &Store,
    env: &Env<'_>,
    selection: &ProviderSelection,
    catalog: Option<&crate::models::ModelCatalog>,
) -> Result<(Outcome, Map<String, Value>), CommandError> {
    let mut document = defaults();
    if let Some(document) = document.as_object_mut() {
        document.insert("provider".into(), json!(selection.provider));
        document.insert("model".into(), json!(selection.model));
    }
    validate_with_catalog(&document, selection, catalog)?;
    write(store, env, selection, document, SETTINGS_RESET, catalog)
}

/// `ada.settings.import`: the legacy `importSettings` patch. `setupCompleted` is internal and is
/// dropped, and `provider`/`model` come from the local selection (the Models screen owns them); the
/// rest of the document is applied exactly as a save applies a post. The legacy patch schema is
/// strict, so an unknown top-level field is refused instead of stored.
pub fn import(
    store: &Store,
    env: &Env<'_>,
    selection: &ProviderSelection,
    document: Value,
) -> Result<(Outcome, Map<String, Value>), CommandError> {
    import_with_catalog(store, env, selection, document, None)
}

/// [`import`] with the runtime model catalog for OpenCode free-model validation.
pub fn import_with_catalog(
    store: &Store,
    env: &Env<'_>,
    selection: &ProviderSelection,
    document: Value,
    catalog: Option<&crate::models::ModelCatalog>,
) -> Result<(Outcome, Map<String, Value>), CommandError> {
    let Some(document) = without_internal_fields(document) else {
        return Err(CommandError::Malformed(
            "the imported settings must be a JSON object".into(),
        ));
    };
    if let Some(unknown) = document.keys().find(|key| !FIELDS.contains(&key.as_str())) {
        return Err(CommandError::Rejected(format!(
            "the imported settings name an unknown field: {unknown}"
        )));
    }
    validate_with_catalog(&Value::Object(document.clone()), selection, catalog)?;
    write(
        store,
        env,
        selection,
        Value::Object(document),
        SETTINGS_IMPORT,
        catalog,
    )
}

/// Drops what an exported file may carry but a patch may not: the internal `setupCompleted` and
/// `orchestratorSkipped`, and the provider and model the provider backend owns. `None` means the
/// document is not an object.
fn without_internal_fields(document: Value) -> Option<Map<String, Value>> {
    let Value::Object(mut document) = document else {
        return None;
    };
    document.remove("setupCompleted");
    document.remove("orchestratorSkipped");
    document.remove("provider");
    document.remove("model");
    strip_obsolete(&mut document);
    Some(document)
}

/// Runs one of [`COMMANDS`] against the store.
pub fn run(
    store: &Store,
    env: &Env<'_>,
    selection: &ProviderSelection,
    action: &str,
    data: Value,
) -> Result<(Outcome, Map<String, Value>), CommandError> {
    run_with_catalog(store, env, selection, action, data, None)
}

/// [`run`] with the runtime model catalog so settings saves/imports validate OpenCode free
/// models with the catalog's own `free` flag, not only the id convention.
pub fn run_with_catalog(
    store: &Store,
    env: &Env<'_>,
    selection: &ProviderSelection,
    action: &str,
    data: Value,
    catalog: Option<&crate::models::ModelCatalog>,
) -> Result<(Outcome, Map<String, Value>), CommandError> {
    match action {
        SETTINGS_SAVE => save_with_catalog(store, env, selection, data, catalog),
        SETTINGS_RESET => reset_with_catalog(store, env, selection, catalog),
        SETTINGS_IMPORT => import_with_catalog(store, env, selection, data, catalog),
        other => Err(CommandError::UnknownRequest(other.to_owned())),
    }
}

/// The settings document an import file holds: JSON, and a settings patch (`setupCompleted` still
/// included, so [`import`] can drop it). Every failure names what is wrong with the file.
pub fn read_import(path: &Path) -> Result<Value, CommandError> {
    // A guard against being handed a disk image: a settings document this port would store is far
    // below this, and the strict size rule still runs on the parsed patch.
    let too_large = || {
        CommandError::Rejected(format!(
            "the settings file {} is too large to import",
            path.display()
        ))
    };
    if std::fs::metadata(path)
        .map_err(|error| {
            CommandError::Rejected(format!(
                "cannot read the settings file {}: {error}",
                path.display()
            ))
        })?
        .len()
        > MAX_IMPORT_BYTES as u64
    {
        return Err(too_large());
    }
    let text = std::fs::read_to_string(path).map_err(|error| {
        CommandError::Rejected(format!(
            "cannot read the settings file {}: {error}",
            path.display()
        ))
    })?;
    if text.len() > MAX_IMPORT_BYTES {
        return Err(too_large());
    }
    let document: Value = serde_json::from_str(&text).map_err(|error| {
        CommandError::Malformed(format!("the settings file is not valid JSON: {error}"))
    })?;
    if !document.is_object() {
        return Err(CommandError::Malformed(
            "the settings file must hold a JSON object".into(),
        ));
    }
    Ok(document)
}

/// Opens the host's open dialog for a JSON settings file and reads what it holds. `None` means the
/// person cancelled. `portal` is [`crate::fs_pick::portal`] in the shell and a stand-in in tests,
/// so no test opens a window.
pub fn pick_import(
    portal: impl FnOnce(&crate::fs_pick::Dialog) -> Result<Vec<String>, crate::fs_pick::Failure>,
) -> Result<Option<Value>, CommandError> {
    let dialog = crate::fs_pick::Dialog::Open {
        title: None,
        multiple: false,
        directory: false,
        filters: vec!["json".into()],
    };
    let uris = match portal(&dialog) {
        Ok(uris) => uris,
        Err(crate::fs_pick::Failure::Cancelled) => return Ok(None),
        Err(crate::fs_pick::Failure::Unavailable(reason)) => {
            return Err(CommandError::Rejected(reason));
        }
    };
    let path = crate::fs_pick::paths_from_uris(&uris)
        .map_err(|error| CommandError::Rejected(error.to_string()))?
        .into_iter()
        .next()
        .ok_or_else(|| CommandError::Rejected("the dialog returned no file".into()))?;
    read_import(Path::new(&path)).map(Some)
}

/// [`pick_import`] with the real portal.
pub fn pick_import_document() -> Result<Option<Value>, CommandError> {
    pick_import(crate::fs_pick::portal)
}

/// How a worker thread hands the picked document back to the shell.
pub type Imported = Arc<dyn Fn(Result<Option<Value>, CommandError>) + Send + Sync>;

/// Opens the import dialog on its own thread and reports what it chose, so the shell never waits
/// for a person and never blocks on a missing portal. A thread that cannot start is a plain error.
pub fn spawn_import(emit: Imported) {
    let worker = emit.clone();
    let spawned = std::thread::Builder::new()
        .name("ada-settings-import".into())
        .spawn(move || worker(pick_import_document()));
    if let Err(error) = spawned {
        emit(Err(CommandError::Rejected(format!(
            "the import dialog could not start: {error}"
        ))));
    }
}

/// The known, exportable settings document: only `FIELDS`, without the internal `setupCompleted`
/// or `orchestratorSkipped`, and without retired keys. The result is what [`import`] accepts
/// (export → import round trip).
pub fn export_document(document: &Value) -> Value {
    let mut out = Map::new();
    if let Some(object) = document.as_object() {
        for field in FIELDS {
            if *field == "setupCompleted" || *field == "orchestratorSkipped" {
                continue;
            }
            if let Some(value) = object.get(*field) {
                out.insert((*field).to_owned(), value.clone());
            }
        }
        strip_obsolete(&mut out);
        sanitize_builder_defaults(&mut out);
    }
    Value::Object(out)
}

/// The exported document as readable UTF-8 JSON, with a trailing newline.
pub fn export_text(document: &Value) -> Result<String, CommandError> {
    let mut text = serde_json::to_string_pretty(document)
        .map_err(|error| CommandError::Rejected(format!("cannot encode the settings: {error}")))?;
    text.push('\n');
    Ok(text)
}

/// The `ada.settings.exported` reply: `{ action, ok, cancelled, path, error? }`.
/// `Ok(Some(path))` is a saved file, `Ok(None)` a cancelled dialog, `Err(reason)` a literal error.
pub fn export_reply(result: Result<Option<String>, String>) -> Value {
    match result {
        Ok(Some(path)) => json!({
            "action": SETTINGS_EXPORT,
            "ok": true,
            "cancelled": false,
            "path": path,
        }),
        Ok(None) => json!({
            "action": SETTINGS_EXPORT,
            "ok": true,
            "cancelled": true,
            "path": null,
        }),
        Err(error) => json!({
            "action": SETTINGS_EXPORT,
            "ok": false,
            "cancelled": false,
            "path": null,
            "error": error,
        }),
    }
}

/// Exports `document` through `portal` and `write` (injected in tests, so no test opens a dialog).
/// The dialog proposes `ada-settings.json` with the `json` filter; cancelling neither writes nor
/// reports an error, and every failure carries its literal reason.
pub fn export_with(
    document: &Value,
    portal: impl FnOnce(&crate::fs_pick::Dialog) -> Result<Vec<String>, crate::fs_pick::Failure>,
    write: impl FnOnce(&Path, &str) -> Result<(), String>,
) -> Value {
    let filtered = export_document(document);
    let text = match export_text(&filtered) {
        Ok(text) => text,
        Err(error) => return export_reply(Err(error.to_string())),
    };
    let dialog = crate::fs_pick::Dialog::Save {
        title: None,
        suggested_name: Some("ada-settings.json".into()),
        filters: vec!["json".into()],
    };
    let uris = match portal(&dialog) {
        Ok(uris) => uris,
        Err(crate::fs_pick::Failure::Cancelled) => return export_reply(Ok(None)),
        Err(crate::fs_pick::Failure::Unavailable(reason)) => return export_reply(Err(reason)),
    };
    let path = match crate::fs_pick::paths_from_uris(&uris) {
        Ok(paths) => match paths.into_iter().next() {
            Some(path) => path,
            None => return export_reply(Err("the dialog returned no file".into())),
        },
        Err(error) => return export_reply(Err(error.to_string())),
    };
    match write(Path::new(&path), &text) {
        Ok(()) => export_reply(Ok(Some(path))),
        Err(error) => export_reply(Err(error)),
    }
}

/// How a worker thread hands the export reply back to the shell.
pub type Exported = Arc<dyn Fn(Value) + Send + Sync>;

/// Runs [`export_with`] on its own thread so neither the shell nor the views wait for a person.
/// `portal` and `write` are the real dialog and writer in the shell and stand-ins in tests.
pub fn spawn_export_with<P, W>(document: Value, portal: P, write: W, emit: Exported)
where
    P: FnOnce(&crate::fs_pick::Dialog) -> Result<Vec<String>, crate::fs_pick::Failure>
        + Send
        + 'static,
    W: FnOnce(&Path, &str) -> Result<(), String> + Send + 'static,
{
    let worker = emit.clone();
    let spawned = std::thread::Builder::new()
        .name("ada-settings-export".into())
        .spawn(move || worker(export_with(&document, portal, write)));
    if let Err(error) = spawned {
        emit(export_reply(Err(format!(
            "the export dialog could not start: {error}"
        ))));
    }
}

/// Opens the save dialog on its own thread and reports the reply (`ada.settings.exported`). A
/// thread that cannot start is a plain error.
pub fn spawn_export(document: Value, emit: Exported) {
    spawn_export_with(
        document,
        crate::fs_pick::portal,
        crate::fs_pick::write_selected,
        emit,
    );
}

/// The `app.settings` text with `provider` and `model` rewritten, or `None` when nothing valid
/// is stored (the mirror is then derived from the selection on every read).
pub fn mirrored_text(
    store: &Store,
    selection: &ProviderSelection,
) -> Result<Option<String>, CommandError> {
    let mut doc = match store.settings().get(SETTINGS_KEY)? {
        Some(text) => match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(doc)) => doc,
            _ => return Ok(None),
        },
        None => {
            // Only the local provider needs a settings document before the first Settings save
            // so the active local selection and `localModel` stay in sync.
            if selection.provider != "local" {
                return Ok(None);
            }
            match defaults() {
                Value::Object(mut doc) => {
                    strip_obsolete(&mut doc);
                    doc
                }
                _ => return Ok(None),
            }
        }
    };
    strip_obsolete(&mut doc);
    sanitize_code_sandbox(&mut doc);
    doc.insert("provider".into(), json!(selection.provider));
    doc.insert("model".into(), json!(selection.model));
    if selection.provider == "local" {
        doc.insert("localModel".into(), json!(selection.model.trim()));
    }
    normalize_custom_providers(&mut doc);
    // Saving a real provider/model selection resolves the explicit omission mark.
    doc.insert("orchestratorSkipped".into(), json!(false));
    if let Some(head) = doc
        .get_mut("orchestratorChain")
        .and_then(Value::as_array_mut)
        .and_then(|a| a.first_mut())
    {
        // A Models default is an API target; preserve its account only for the same provider.
        if head["provider"] != selection.provider {
            head.as_object_mut().map(|o| o.remove("account"));
        }
        head["provider"] = json!(selection.provider);
        head["model"] = json!(selection.model);
        if let Some(o) = head.as_object_mut() {
            o.remove("runtime");
            o.remove("source");
        }
    }
    Ok(serde_json::to_string(&Value::Object(doc)).ok())
}

/// What the Settings views need to draw their controls, so the TSX keeps no copy of the lists.
pub fn choices() -> Value {
    json!({
        "themes": THEMES.iter().map(|(id, label)| {
            let p = crate::theme::Palette::for_theme(id);
            let hex = |c: u32| format!("#{c:06x}");
            json!({ "id": id, "label": label, "dark": p.dark, "swatch": [hex(p.surface), hex(p.primary), hex(p.card), hex(p.text)] })
        }).collect::<Vec<_>>(),
        "languages": LANGUAGES.iter().map(|(code, label, dir)| json!({ "code": code, "label": label, "dir": dir })).collect::<Vec<_>>(),
        "uiFontSizes": UI_FONT_SIZES,
        "uiFonts": ui_fonts(),
        "monoFonts": MONO_FONTS,
        "terminalFonts": terminal_fonts(),
        "densities": DENSITIES,
        "updateChannels": UPDATE_CHANNELS,
        "codeSandboxes": code_sandboxes(),
        "followUps": FOLLOW_UPS,
        "retentionActions": RETENTION_ACTIONS,
        "permissionModes": ada_domain::PermissionMode::EFFECTIVE.iter().map(|mode| mode.as_str()).collect::<Vec<_>>(),
        "budgetProviders": budget_providers(),
        "cornerRadius": { "min": 0, "max": CORNER_RADIUS_MAX, "default": DEFAULT_CORNER_RADIUS },
        "ranges": {
            "maxToolIterations": [0, 1000000],
            "goalMaxTurns": [1, 200],
            "approvalTimeoutMinutes": [1, 1440],
            "questionTimeoutMinutes": [1, 1440],
            "sessionRetentionDays": [0, 3650],
            "budgetWarnPercent": [1, 100],
        },
    })
}

