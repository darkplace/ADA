//! Specialist OAuth, `RuntimeHealth`, `FreeChain` health/test, `listModels` (`/models`) and
//! Usage CSV export (wave 4, slice 1.3).
//!
//! Every post runs on its own worker thread via [`crate::wave4::spawn`] (rule 45).
//! No credential is written into the repository, and no browser/desktop handler is spawned.
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use ada_store::{KEYRING_SERVICE, Keyring, Store, provider_account};
use serde_json::{Map, Value, json};

use crate::wave4::{Ctx, Emit, cap, first_line, http, now_ms, run_capture, spawn};

pub const SPECIALIST_AUTH: &str = "ada.specialist.auth";
pub const RUNTIME_HEALTH: &str = "ada.runtime.health";
pub const RUNTIME_REFRESH: &str = "ada.runtime.refresh";
pub const FREECHAIN_HEALTH: &str = "ada.freechain.health";
pub const FREECHAIN_TEST: &str = "ada.freechain.test";
pub const PROVIDER_MODELS: &str = "ada.provider.models";
pub const USAGE_EXPORT_CSV: &str = "ada.usage.exportCsv";

pub const COMMANDS: [&str; 7] = [
    SPECIALIST_AUTH,
    RUNTIME_HEALTH,
    RUNTIME_REFRESH,
    FREECHAIN_HEALTH,
    FREECHAIN_TEST,
    PROVIDER_MODELS,
    USAGE_EXPORT_CSV,
];

pub const RUNTIMES: [&str; 6] = [
    "claude",
    "codex",
    "agy",
    "cursor",
    "opencode",
    "commandcode",
];

const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
const CLI_TIMEOUT: Duration = Duration::from_secs(12);

/// Process-wide cache of the latest `RuntimeHealth` map (used by `ada.runtime.health` when not
/// forced via `ada.runtime.refresh`).
fn health_cache() -> &'static Mutex<Map<String, Value>> {
    static CACHE: OnceLock<Mutex<Map<String, Value>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(Map::new()))
}

/// Entry point for all slice-1.3 posts.
pub fn handle(action: &'static str, data: Value, ctx: Ctx, emit: Emit) {
    let event = if action == RUNTIME_REFRESH {
        RUNTIME_HEALTH
    } else {
        action
    };
    let input = data.clone();
    spawn(event, data, emit, move || match action {
        SPECIALIST_AUTH => specialist_auth(&input, &ctx),
        RUNTIME_HEALTH => runtime_health(&input, &ctx, false),
        RUNTIME_REFRESH => runtime_health(&input, &ctx, true),
        FREECHAIN_HEALTH => freechain_health(&ctx),
        FREECHAIN_TEST => freechain_test(&input, &ctx),
        PROVIDER_MODELS => provider_models(&input, &ctx),
        USAGE_EXPORT_CSV => usage_export_csv(&input, &ctx),
        _ => json!({ "error": format!("unknown health command {action}") }),
    });
}

// ---------------------------------------------------------------------------------------------
// Specialist auth (`ada.specialist.auth`) & runtime health (`ada.runtime.health` / `.refresh`)
// ---------------------------------------------------------------------------------------------

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

fn which(cmd: &str) -> Option<String> {
    crate::platform::which::which(cmd).map(|path| path.display().to_string())
}

fn runtime_binary(runtime: &str) -> Option<String> {
    let agy_env = std::env::var("AGY_BIN").ok();
    runtime_binary_lookup(
        runtime,
        crate::platform::dirs::TargetOs::current(),
        which,
        agy_env.as_deref(),
    )
}

/// The CLI binary for a specialist runtime using the portable lookup for `os`. Shared by the
/// runtime health probe and the tooling installer/verifier so both agree on what "installed"
/// means.
pub(crate) fn runtime_binary_lookup(
    runtime: &str,
    os: crate::platform::dirs::TargetOs,
    mut which: impl FnMut(&str) -> Option<String>,
    agy_env: Option<&str>,
) -> Option<String> {
    match runtime {
        "claude" => which("claude"),
        "codex" => which("codex"),
        "agy" => agy_env
            .map(str::trim)
            .filter(|s| !s.is_empty() && Path::new(s).exists())
            .map(str::to_owned)
            .or_else(|| which("agy"))
            .or_else(|| which("antigravity")),
        "cursor" => which("grok")
            .or_else(|| which("cursor-agent"))
            .or_else(|| which("agent")),
        "opencode" => which("opencode"),
        "commandcode" => match os {
            // `cmd` is the Windows command interpreter, not CommandCode's CLI.
            crate::platform::dirs::TargetOs::Windows => which("commandcode")
                .or_else(|| which("command-code"))
                .or_else(|| which("cmdc")),
            _ => which("cmd")
                .or_else(|| which("commandcode"))
                .or_else(|| which("command-code")),
        },
        _ => None,
    }
}

fn login_command_for(runtime: &str) -> &'static str {
    match runtime {
        "claude" => "claude auth login --claudeai",
        "codex" => "codex login",
        "agy" => "agy login",
        "cursor" => "grok login",
        "opencode" => "Configure the OpenCode Console API key in Settings > Providers",
        "commandcode" => "Sign in to Command Code or configure its API key in Settings > Providers",
        _ => "",
    }
}

fn resolved_key(
    settings: &Value,
    keyring: &Result<Arc<dyn Keyring>, ada_store::KeyringError>,
    provider: &str,
) -> Option<crate::providers::ResolvedCredential> {
    let ring = keyring.as_ref().ok().map(|ring| ring.as_ref());
    crate::providers::resolve_credential(
        settings,
        ring,
        provider,
        &crate::providers::KeySources::live(),
    )
}

#[derive(Debug, Default)]
struct AuthStatus {
    installed: bool,
    ready: bool,
    signed_in: bool,
    account: Option<String>,
    plan: Option<String>,
    expires_at: Option<String>,
    detail: Option<String>,
    credential_state: Option<crate::providers::CredentialState>,
    credential_source: Option<crate::providers::CredentialSource>,
}

fn read_json_file(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn probe_claude() -> AuthStatus {
    let Some(bin) = runtime_binary("claude") else {
        return AuthStatus {
            detail: Some("claude CLI not found on PATH".into()),
            ..Default::default()
        };
    };
    let mut out = AuthStatus {
        installed: true,
        ready: true,
        ..Default::default()
    };
    if let Ok((_, raw)) = run_capture(&bin, &["auth", "status", "--json"], CLI_TIMEOUT) {
        if let (Some(start), Some(end)) = (raw.find('{'), raw.rfind('}')) {
            if let Ok(parsed) = serde_json::from_str::<Value>(&raw[start..=end]) {
                out.signed_in = parsed["loggedIn"].as_bool() == Some(true);
                out.account = parsed["email"].as_str().map(str::to_owned);
                out.plan = parsed["subscriptionType"].as_str().map(str::to_owned);
                if !out.signed_in {
                    out.detail = Some("Sign in with: claude auth login --claudeai".into());
                }
                return out;
            }
        }
    }
    if let Some(home) = home_dir() {
        let creds = home.join(".claude").join(".credentials.json");
        if let Some(val) = read_json_file(&creds) {
            if val["claudeAiOauth"]["accessToken"].as_str().is_some() {
                out.signed_in = true;
                out.plan = val["claudeAiOauth"]["subscriptionType"].as_str().map(str::to_owned);
                out.expires_at = val["claudeAiOauth"]["expiresAt"].as_i64().map(|n| n.to_string());
                return out;
            }
        }
    }
    out.detail = Some("Not signed in".into());
    out
}

fn probe_codex() -> AuthStatus {
    let Some(bin) = runtime_binary("codex") else {
        return AuthStatus {
            detail: Some("codex CLI not found on PATH".into()),
            ..Default::default()
        };
    };
    let mut out = AuthStatus {
        installed: true,
        ready: true,
        ..Default::default()
    };
    if let Some(home) = home_dir() {
        let auth_path = home.join(".codex").join("auth.json");
        if let Some(val) = read_json_file(&auth_path) {
            let has_token = val["tokens"]["access_token"].as_str().is_some()
                || val["OPENAI_API_KEY"].as_str().is_some();
            if has_token {
                out.signed_in = true;
                out.account = val["tokens"]["account_id"]
                    .as_str()
                    .or_else(|| val["email"].as_str())
                    .map(str::to_owned);
                out.plan = val["plan"].as_str().map(str::to_owned);
                return out;
            }
        }
    }
    if let Ok((ok, raw)) = run_capture(&bin, &["login", "status"], CLI_TIMEOUT) {
        if ok && !raw.to_ascii_lowercase().contains("not logged in") {
            out.signed_in = true;
            out.detail = Some(cap(&first_line(&raw), 160));
            return out;
        }
    }
    out.detail = Some("Sign in with: codex login".into());
    out
}

fn probe_agy() -> AuthStatus {
    let Some(bin) = runtime_binary("agy") else {
        return AuthStatus {
            detail: Some("agy CLI not found on PATH".into()),
            ..Default::default()
        };
    };
    let mut out = AuthStatus {
        installed: true,
        ready: true,
        ..Default::default()
    };
    if let Some(home) = home_dir() {
        for rel in [
            ".config/agy/antigravity-oauth-token",
            ".gemini/antigravity/oauth_creds.json",
        ] {
            if let Some(val) = read_json_file(&home.join(rel)) {
                out.signed_in = true;
                out.expires_at = val["token"]["expiry"]
                    .as_str()
                    .or_else(|| val["expiry_date"].as_str())
                    .map(str::to_owned);
                out.account = val["email"].as_str().map(str::to_owned);
                return out;
            }
        }
    }
    if let Ok((ok, raw)) = run_capture(&bin, &["auth", "status"], CLI_TIMEOUT) {
        if ok && !raw.to_ascii_lowercase().contains("not logged in") {
            out.signed_in = true;
            out.detail = Some(cap(&first_line(&raw), 160));
            return out;
        }
    }
    out.detail = Some("Sign in with: agy login".into());
    out
}

fn xai_key_present() -> bool {
    std::env::var("XAI_API_KEY")
        .ok()
        .is_some_and(|key| !key.trim().is_empty())
}

fn cursor_detail() -> String {
    "Sign in with: grok login (or set XAI_API_KEY)".into()
}

fn probe_cursor() -> AuthStatus {
    let Some(bin) = runtime_binary("cursor") else {
        return AuthStatus {
            detail: Some("Grok Build CLI not found on PATH".into()),
            ..Default::default()
        };
    };
    let mut out = AuthStatus {
        installed: true,
        ready: true,
        ..Default::default()
    };
    if xai_key_present() {
        out.signed_in = true;
        return out;
    }
    // Legacy Cursor sessions keep working with the renamed runtime.
    if let Some(home) = home_dir() {
        for rel in [".config/cursor/auth.json", ".grok/auth.json"] {
            if home.join(rel).is_file() {
                out.signed_in = true;
                return out;
            }
        }
    }
    // The legacy `cursor-agent` still reports its session by JSON; `grok` has no such probe.
    if Path::new(&bin)
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name == "cursor-agent" || name == "agent")
        && let Ok((ok, raw)) = run_capture(&bin, &["status", "--format", "json"], CLI_TIMEOUT)
    {
        if let (Some(start), Some(end)) = (raw.find('{'), raw.rfind('}')) {
            if let Ok(parsed) = serde_json::from_str::<Value>(&raw[start..=end]) {
                out.signed_in = parsed["isAuthenticated"].as_bool() == Some(true) || ok;
                out.account = parsed["userInfo"]["email"].as_str().map(str::to_owned);
                out.plan = parsed["membershipType"].as_str().map(str::to_owned);
                if !out.signed_in {
                    out.detail = Some(cursor_detail());
                }
                return out;
            }
        }
    }
    out.detail = Some(cursor_detail());
    out
}

/// Pure OpenCode health state: `installed` is binary presence and `ready` is the cached
/// `--version` probe result, kept separate. The installed CLI is ready for free models without
/// sign-in only when the probe passed; Console/Go keys are separate facts for paid models and no
/// plan is ever invented.
fn probe_opencode_status(
    installed: bool,
    ready_probe: bool,
    has_console_key: bool,
    has_go_key: bool,
) -> AuthStatus {
    let ready = installed && ready_probe;
    let free_status = if ready {
        "OpenCode CLI installed and ready for free models (no sign-in required)."
    } else if installed {
        "The OpenCode CLI is installed but its readiness probe did not pass; install or Repair it from ADA to use free models."
    } else {
        "The OpenCode CLI is not installed; install or Repair it from ADA to use free models."
    };
    let paid_status = if has_console_key && has_go_key {
        "OpenCode Zen Console key and OpenCode Go key configured for paid models."
    } else if has_console_key {
        "OpenCode Zen Console key configured for paid models."
    } else if has_go_key {
        "OpenCode Go key configured for its paid quota."
    } else {
        "Paid OpenCode Zen models need a Console API key in Settings > Providers."
    };
    let payload_note = if has_go_key && !has_console_key {
        " Paid OpenCode Zen models need a Console API key in Settings > Providers."
    } else {
        ""
    };
    let detail = if has_console_key || has_go_key {
        format!("{paid_status} {free_status}{payload_note}")
    } else {
        format!("{free_status} {paid_status}")
    };
    AuthStatus {
        installed,
        ready,
        signed_in: has_console_key || has_go_key,
        detail: Some(detail),
        ..Default::default()
    }
}

fn probe_opencode(ctx: &Ctx) -> AuthStatus {
    let installed = runtime_binary("opencode").is_some();
    // Readiness uses the same fail-closed cached `--version` probe as snapshot/chat; binary
    // presence alone is not readiness. Console/Go keys stay separate facts for paid access.
    let ready_probe = crate::providers::opencode_cli_ready_cached();
    let console = resolved_key(&ctx.settings, &ctx.keyring, "opencode");
    let go = resolved_key(&ctx.settings, &ctx.keyring, "opencode-go");
    let console_fact = ctx
        .credential_store
        .fact_for("opencode", console.as_ref());
    let go_fact = ctx
        .credential_store
        .fact_for("opencode-go", go.as_ref());
    let rejected = console_fact.state == crate::providers::CredentialState::Rejected
        || go_fact.state == crate::providers::CredentialState::Rejected;
    let has_console = console.is_some()
        && console_fact.state != crate::providers::CredentialState::Rejected;
    let has_go =
        go.is_some() && go_fact.state != crate::providers::CredentialState::Rejected;
    let mut status = probe_opencode_status(installed, ready_probe, has_console, has_go);
    if rejected {
        let (provider, fact) =
            if console_fact.state == crate::providers::CredentialState::Rejected {
                ("opencode", console_fact)
            } else {
                ("opencode-go", go_fact)
            };
        status.credential_state = Some(crate::providers::CredentialState::Rejected);
        status.credential_source = Some(fact.source);
        let note = crate::providers::auth_rejection_message(provider, fact.source, None);
        status.detail = Some(match status.detail.take() {
            Some(detail) => format!("{note} {detail}"),
            None => note,
        });
    } else if let Some(fact) = console.as_ref().map(|_| console_fact) {
        status.credential_state = Some(fact.state);
        status.credential_source = Some(fact.source);
    } else if let Some(fact) = go.as_ref().map(|_| go_fact) {
        status.credential_state = Some(fact.state);
        status.credential_source = Some(fact.source);
    } else {
        status.credential_state = Some(crate::providers::CredentialState::Missing);
        status.credential_source = Some(crate::providers::CredentialSource::None);
    }
    status
}

/// Pure Command Code health state: without a real credential (settings/keyring/env or the CLI
/// auth file) the installed binary is not ready for free or paid use; status asks to sign in or
/// configure the key without inventing a plan.
fn probe_commandcode_status(installed: bool, has_credential: bool) -> AuthStatus {
    let detail = if has_credential {
        None
    } else if installed {
        Some(
            "Command Code needs a credential: sign in to Command Code or configure its API key in Settings > Providers."
                .into(),
        )
    } else {
        Some(
            "Command Code CLI not installed. Configure its API key in Settings > Providers or install its CLI and sign in."
                .into(),
        )
    };
    AuthStatus {
        installed,
        ready: installed && has_credential,
        signed_in: has_credential,
        detail,
        ..Default::default()
    }
}

fn probe_commandcode(ctx: &Ctx) -> AuthStatus {
    let installed = runtime_binary("commandcode").is_some();
    let account = home_dir()
        .and_then(|home| read_json_file(&home.join(".commandcode/auth.json")))
        .and_then(|val| {
            val["userName"]
                .as_str()
                .or_else(|| val["email"].as_str())
                .or_else(|| val["account"].as_str())
                .map(str::to_owned)
        });
    // Resolves {env}/keyring, COMMAND_CODE_API_KEY and ~/.commandcode/auth.json apiKey or token.
    let resolved = resolved_key(&ctx.settings, &ctx.keyring, "commandcode");
    let fact = ctx.credential_store.fact_for("commandcode", resolved.as_ref());
    let rejected = fact.state == crate::providers::CredentialState::Rejected;
    let has_credential = resolved.is_some() && !rejected;
    let mut out = probe_commandcode_status(installed, has_credential);
    out.account = account;
    out.credential_state = Some(if rejected {
        crate::providers::CredentialState::Rejected
    } else if resolved.is_some() {
        crate::providers::CredentialState::Present
    } else {
        crate::providers::CredentialState::Missing
    });
    out.credential_source = Some(fact.source);
    if rejected {
        out.detail = Some(crate::providers::auth_rejection_message(
            "commandcode",
            fact.source,
            None,
        ));
    }
    out
}

fn probe_runtime(runtime: &str, ctx: &Ctx) -> AuthStatus {
    let mut status = match runtime {
        "claude" => probe_claude(),
        "codex" => probe_codex(),
        "agy" => probe_agy(),
        "cursor" => probe_cursor(),
        "opencode" => probe_opencode(ctx),
        "commandcode" => probe_commandcode(ctx),
        _ => AuthStatus {
            detail: Some(format!("Unknown runtime {runtime}")),
            ..Default::default()
        },
    };
    if status.credential_state.is_none() {
        status.credential_state = Some(if status.signed_in {
            crate::providers::CredentialState::Present
        } else {
            crate::providers::CredentialState::Missing
        });
        status.credential_source = Some(if status.signed_in {
            crate::providers::CredentialSource::CliAuth
        } else {
            crate::providers::CredentialSource::None
        });
    }
    status
}

fn auth_status_reply(runtime: &str, action: &str, status: &AuthStatus, ok: bool, detail: Option<String>, error: Option<String>) -> Value {
    let mut reply = json!({
        "runtime": runtime,
        "action": action,
        "ok": ok,
        "signedIn": status.signed_in,
        "loggedIn": status.signed_in,
    });
    if let Some(acc) = &status.account {
        reply["account"] = json!(acc);
    }
    if let Some(plan) = &status.plan {
        reply["plan"] = json!(plan);
    }
    if let Some(d) = detail.or_else(|| status.detail.clone()) {
        reply["detail"] = json!(d);
    }
    if let Some(e) = error {
        reply["error"] = json!(e);
    }
    reply
}

fn specialist_auth(data: &Value, ctx: &Ctx) -> Value {
    let runtime = data["runtime"].as_str().unwrap_or("").trim().to_ascii_lowercase();
    let action = data["action"].as_str().unwrap_or("status").trim();
    if !RUNTIMES.contains(&runtime.as_str()) {
        return json!({
            "runtime": runtime,
            "action": action,
            "ok": false,
            "signedIn": false,
            "loggedIn": false,
            "error": format!("Unknown specialist runtime '{runtime}'"),
        });
    }
    match action {
        "status" => {
            let st = probe_runtime(&runtime, ctx);
            auth_status_reply(&runtime, action, &st, true, None, None)
        }
        "copyLogin" => {
            let cmd = login_command_for(&runtime);
            let st = probe_runtime(&runtime, ctx);
            auth_status_reply(&runtime, action, &st, true, Some(cmd.to_owned()), None)
        }
        "login" => {
            // If the caller supplied an API token/key (e.g. for opencode/commandcode/cursor/codex),
            // persist it in its own provider keyring slot without touching the repo or mixing it
            // into another provider (`opencode` stays the paid Console key, never `opencode-go`).
            if let Some(token) = data["token"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                let slot_provider = runtime.as_str();
                if let Ok(kr) = &ctx.keyring {
                    if let Err(err) = kr.set(KEYRING_SERVICE, &provider_account(slot_provider), token) {
                        let st = probe_runtime(&runtime, ctx);
                        return auth_status_reply(&runtime, action, &st, false, None, Some(err.to_string()));
                    }
                    ctx.credential_store.invalidate(slot_provider);
                    let st = probe_runtime(&runtime, ctx);
                    return auth_status_reply(
                        &runtime,
                        action,
                        &st,
                        true,
                        Some("Credentials stored in keyring.".into()),
                        None,
                    );
                }
            }
            let st = probe_runtime(&runtime, ctx);
            if st.signed_in {
                return auth_status_reply(&runtime, action, &st, true, Some("Already signed in.".into()), None);
            }
            if runtime == "opencode" {
                return auth_status_reply(
                    &runtime,
                    action,
                    &st,
                    st.installed,
                    Some("OpenCode free models use the installed OpenCode CLI without sign-in. Paid OpenCode Zen models need a Console API key in Settings > Providers.".into()),
                    (!st.installed).then(|| "OpenCode CLI is not installed. Install or Repair it from ADA.".into()),
                );
            }
            let detail = if runtime == "commandcode" {
                "Sign in to Command Code or configure its API key in Settings > Providers.".to_owned()
            } else {
                let cmd = login_command_for(&runtime);
                format!("Run `{cmd}` in the terminal to complete sign-in.")
            };
            auth_status_reply(
                &runtime,
                action,
                &st,
                st.installed,
                Some(detail),
                (!st.installed).then(|| format!("{runtime} CLI is not installed on PATH.")),
            )
        }
        "logout" => {
            let slot_provider = runtime.as_str();
            if let Ok(kr) = &ctx.keyring {
                let _ = kr.delete(KEYRING_SERVICE, &provider_account(slot_provider));
            }
            ctx.credential_store.invalidate(slot_provider);
            let cli_res = match runtime.as_str() {
                "claude" => runtime_binary("claude").map(|b| run_capture(&b, &["auth", "logout"], CLI_TIMEOUT)),
                "codex" => runtime_binary("codex").map(|b| run_capture(&b, &["logout"], CLI_TIMEOUT)),
                "agy" => runtime_binary("agy").map(|b| run_capture(&b, &["auth", "logout"], CLI_TIMEOUT)),
                "cursor" => runtime_binary("cursor").map(|b| run_capture(&b, &["logout"], CLI_TIMEOUT)),
                "opencode" => runtime_binary("opencode").map(|b| run_capture(&b, &["auth", "logout"], CLI_TIMEOUT)),
                "commandcode" => runtime_binary("commandcode").map(|b| run_capture(&b, &["logout"], CLI_TIMEOUT)),
                _ => None,
            };
            let st = probe_runtime(&runtime, ctx);
            match cli_res {
                Some(Ok((true, out))) => auth_status_reply(
                    &runtime,
                    action,
                    &st,
                    true,
                    Some(cap(&first_line(&out), 160)),
                    None,
                ),
                Some(Ok((false, out))) => auth_status_reply(
                    &runtime,
                    action,
                    &st,
                    !st.signed_in,
                    None,
                    st.signed_in.then(|| cap(&first_line(&out), 200)),
                ),
                Some(Err(err)) => auth_status_reply(&runtime, action, &st, !st.signed_in, None, Some(err)),
                None => auth_status_reply(
                    &runtime,
                    action,
                    &st,
                    true,
                    Some("Cleared local session credentials.".into()),
                    None,
                ),
            }
        }
        other => json!({
            "runtime": runtime,
            "action": other,
            "ok": false,
            "signedIn": false,
            "loggedIn": false,
            "error": format!("Unsupported specialist auth action '{other}'"),
        }),
    }
}

fn quota_provider_for_runtime(runtime: &str) -> &'static str {
    match runtime {
        "opencode" => "opencode-go",
        "claude" => "claude",
        "codex" => "codex",
        "agy" => "agy",
        "cursor" => "cursor",
        "commandcode" => "commandcode",
        _ => "",
    }
}

/// Whether a quota failure means the stored credential is expired or rejected. The row must not
/// claim a valid session nor paint an expired paid quota in that case.
fn auth_error_quota(pq: &crate::quota::ProviderQuota) -> bool {
    let Some(error) = pq.error.as_deref() else {
        return false;
    };
    let lower = error.to_ascii_lowercase();
    [
        "expired",
        "no saved key",
        "not signed in",
        "invalid key",
        "unauthorized",
        "http 401",
        "http 403",
        "401",
        "403",
        "authentication",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// Resolves the row's session state together with the provider quota: a quota auth failure
/// invalidates the session (no plan, no quota, login command in `detail`); a row without a valid
/// session never attaches quota; quota is only attached when the session is valid and the quota
/// did not fail for authentication.
fn runtime_row_with_quota(
    runtime: &str,
    mut st: AuthStatus,
    checked_at: i64,
    quota: Option<&crate::quota::ProviderQuota>,
) -> Value {
    let mut quota = quota;
    if let Some(pq) = quota {
        if auth_error_quota(pq) {
            st.signed_in = false;
            st.plan = None;
            st.credential_state = Some(crate::providers::CredentialState::Rejected);
            if runtime != "opencode" {
                st.ready = false;
            }
            if st.credential_source.is_none() {
                st.credential_source = Some(crate::providers::CredentialSource::CliAuth);
            }
            st.detail = Some(match runtime {
                "opencode" if st.ready => "OpenCode quota rejected the stored key. Free OpenCode models still run through the installed OpenCode CLI without sign-in.".into(),
                "opencode" => "OpenCode quota rejected the stored key. Free OpenCode models need the OpenCode CLI readiness probe to pass.".into(),
                "commandcode" => "Command Code needs a credential: sign in to Command Code or configure its API key in Settings > Providers.".into(),
                _ => pq
                    .error
                    .clone()
                    .filter(|error| !error.trim().is_empty())
                    .unwrap_or_else(|| format!("Sign in with: {}", login_command_for(runtime))),
            });
            quota = None;
        }
    }
    if !st.signed_in {
        st.plan = None;
        quota = None;
    }
    let q_val = quota.map(summarize_quota);
    runtime_row(runtime, st, checked_at, q_val)
}

fn summarize_quota(pq: &crate::quota::ProviderQuota) -> Value {
    let best_window = pq
        .groups
        .iter()
        .flat_map(|g| g.windows.iter())
        .min_by(|a, b| a.remaining.partial_cmp(&b.remaining).unwrap_or(std::cmp::Ordering::Equal));
    let mut obj = Map::new();
    if let Some(win) = best_window {
        obj.insert("remainingPct".into(), json!((win.remaining * 100.0).round()));
        if let Some(reset) = &win.reset_at {
            obj.insert("resetAt".into(), json!(reset));
        }
        obj.insert("detail".into(), json!(format!("{}: {}%", win.window, (win.remaining * 100.0).round())));
    } else if let Some(err) = &pq.error {
        obj.insert("detail".into(), json!(cap(err, 160)));
    }
    Value::Object(obj)
}

fn runtime_health(data: &Value, ctx: &Ctx, force: bool) -> Value {
    let filter = data["runtime"].as_str().map(str::trim).filter(|s| !s.is_empty());
    let targets: Vec<&str> = match filter {
        Some(r) if RUNTIMES.contains(&r) => vec![r],
        _ => RUNTIMES.to_vec(),
    };

    if !force {
        if let Ok(cache) = health_cache().lock() {
            if !cache.is_empty() && targets.iter().all(|r| cache.contains_key(*r)) {
                let mut out = Map::new();
                for r in &targets {
                    if let Some(v) = cache.get(*r) {
                        out.insert((*r).to_owned(), v.clone());
                    }
                }
                return json!({ "runtimes": runtimes_array(&out) });
            }
        }
    }

    let now = now_ms();
    let quotas_map: std::collections::HashMap<String, crate::quota::ProviderQuota> = {
        let kr = ctx.keyring.clone();
        let settings = ctx.settings.clone();
        let io = crate::quota::Io::real(
            now,
            Some(ctx.credential_store.clone()),
            Box::new(move |provider| resolved_key(&settings, &kr, provider)),
        );
        let q = crate::quota::Quotas::new();
        q.collect(&io)
            .into_iter()
            .map(|pq| (pq.provider.clone(), pq))
            .collect()
    };

    let probed: Vec<(String, Value)> = std::thread::scope(|scope| {
        let handles: Vec<_> = targets
            .iter()
            .map(|&rt| {
                let q_entry = quotas_map.get(quota_provider_for_runtime(rt)).cloned();
                scope.spawn(move || {
                    let st = probe_runtime(rt, ctx);
                    let row = runtime_row_with_quota(rt, st, now_ms(), q_entry.as_ref());
                    (rt.to_owned(), row)
                })
            })
            .collect();
        handles.into_iter().filter_map(|h| h.join().ok()).collect()
    });

    let mut runtimes = Map::new();
    if let Ok(mut cache) = health_cache().lock() {
        for (rt, row) in probed {
            cache.insert(rt.clone(), row.clone());
            runtimes.insert(rt, row);
        }
    }
    json!({ "runtimes": runtimes_array(&runtimes) })
}

/// Canonical `RuntimeHealth` row (`parity-contract-reconciliation` §1.1).
fn runtime_row(runtime: &str, st: AuthStatus, checked_at: i64, quota: Option<Value>) -> Value {
    let credential_state = st.credential_state.unwrap_or(if st.signed_in {
        crate::providers::CredentialState::Present
    } else {
        crate::providers::CredentialState::Missing
    });
    let credential_source = st.credential_source.unwrap_or(if st.signed_in {
        crate::providers::CredentialSource::CliAuth
    } else {
        crate::providers::CredentialSource::None
    });
    let mut row = json!({
        "runtime": runtime,
        "installed": st.installed,
        "cliInstalled": st.installed,
        "signedIn": st.signed_in,
        "ready": st.ready,
        "models": Vec::<String>::new(),
        "checkedAt": checked_at,
        "credentialState": credential_state.as_str(),
        "credentialSource": credential_source.as_str(),
    });
    if let Some(acc) = st.account {
        row["account"] = json!(acc);
    }
    if let Some(plan) = st.plan {
        row["plan"] = json!(plan);
    }
    if let Some(exp) = st.expires_at {
        row["expiresAt"] = json!(exp);
    }
    if let Some(detail) = st.detail {
        row["detail"] = json!(detail);
    }
    if let Some(q) = quota {
        if q.as_object().is_some_and(|m| !m.is_empty()) {
            row["quota"] = q;
        }
    }
    row
}

/// Orders a runtime-keyed map of rows as the canonical array (`claude`, `codex`, `agy`,
/// `cursor`, `opencode`, `commandcode`); each row carries its own `runtime` key.
pub fn runtimes_array(map: &Map<String, Value>) -> Value {
    let rows: Vec<Value> = RUNTIMES
        .iter()
        .filter_map(|rt| {
            let mut row = map.get(*rt)?.clone();
            if let Some(obj) = row.as_object_mut() {
                obj.entry("runtime").or_insert_with(|| json!(rt));
                let installed = obj.get("installed").cloned().unwrap_or(json!(false));
                obj.entry("cliInstalled").or_insert(installed.clone());
                obj.entry("ready").or_insert(json!(installed.as_bool().unwrap_or(false)));
                obj.entry("models").or_insert(json!([]));
            }
            Some(row)
        })
        .collect();
    Value::Array(rows)
}

// ---------------------------------------------------------------------------------------------
// FreeChain health & test (`ada.freechain.health`, `ada.freechain.test`)
// ---------------------------------------------------------------------------------------------

struct ProbeTarget {
    id: String,
    provider: String,
    model: String,
    base_url: String,
    api_key: Option<String>,
    credential_source: crate::providers::CredentialSource,
    credential_store: Option<crate::providers::CredentialStore>,
    key_required: bool,
}

/// OpenCode free models are CLI-routed only: health/freechain never probes them over HTTP.
const OPENCODE_FREE_NO_HTTP: &str =
    "OpenCode free models run through the local OpenCode CLI; no HTTP probe is available.";

/// Whether `model` is a free OpenCode model according to runtime catalog metadata only.
fn opencode_free_by_catalog(ctx: &Ctx, model: &str) -> bool {
    crate::models::model_is_free(
        "opencode",
        model,
        ctx.model_catalog.free_for("opencode", model),
    )
}

fn probe_openai_target(target: &ProbeTarget) -> Value {
    let checked_at = now_ms();
    if target.base_url.trim().is_empty() {
        return json!({
            "id": target.id,
            "provider": target.provider,
            "model": target.model,
            "ok": false,
            "error": "No base URL configured for this target.",
            "checkedAt": checked_at,
        });
    }
    if target.key_required && target.api_key.as_deref().is_none_or(|k| k.trim().is_empty()) {
        return json!({
            "id": target.id,
            "provider": target.provider,
            "model": target.model,
            "ok": false,
            "error": "No API key configured in keyring.",
            "checkedAt": checked_at,
        });
    }
    let url = format!("{}/models", target.base_url.trim_end_matches('/'));
    let mut headers: Vec<(&str, String)> = Vec::new();
    if let Some(key) = target.api_key.as_deref().filter(|k| !k.trim().is_empty()) {
        headers.push(("Authorization", format!("Bearer {key}")));
    }
    let credential = target
        .api_key
        .as_deref()
        .filter(|key| !key.trim().is_empty())
        .map(|value| crate::providers::ResolvedCredential {
            value: value.to_owned(),
            source: target.credential_source,
        });
    let record = |accepted: bool| {
        if let (Some(store), Some(credential)) = (&target.credential_store, &credential) {
            let fingerprint = crate::providers::credential_fingerprint(
                &target.provider,
                credential.source,
                &credential.value,
            );
            if accepted {
                store.mark_accepted(&target.provider, credential.source, fingerprint);
            } else {
                store.mark_rejected(&target.provider, credential.source, fingerprint);
            }
        }
    };
    let started = Instant::now();
    match http("GET", &url, &headers, None, PROBE_TIMEOUT, 2 * 1024 * 1024) {
        Ok((status, text)) => {
            let latency_ms = started.elapsed().as_millis() as u64;
            if status == 401 || status == 403 {
                record(false);
                return json!({
                    "id": target.id,
                    "provider": target.provider,
                    "model": target.model,
                    "ok": false,
                    "latencyMs": latency_ms,
                    "error": crate::providers::auth_rejection_message(
                        &target.provider,
                        target.credential_source,
                        Some(status),
                    ),
                    "credentialState": "rejected",
                    "credentialSource": target.credential_source.as_str(),
                    "checkedAt": checked_at,
                });
            }
            if status == 402 {
                return json!({
                    "id": target.id,
                    "provider": target.provider,
                    "model": target.model,
                    "ok": false,
                    "latencyMs": latency_ms,
                    "error": "No remaining quota (HTTP 402).",
                    "checkedAt": checked_at,
                });
            }
            if status == 429 {
                return json!({
                    "id": target.id,
                    "provider": target.provider,
                    "model": target.model,
                    "ok": false,
                    "latencyMs": latency_ms,
                    "error": "Rate limited (HTTP 429).",
                    "checkedAt": checked_at,
                });
            }
            if !(200..300).contains(&status) {
                return json!({
                    "id": target.id,
                    "provider": target.provider,
                    "model": target.model,
                    "ok": false,
                    "latencyMs": latency_ms,
                    "error": format!("Endpoint answered HTTP {status}."),
                    "checkedAt": checked_at,
                });
            }
            let ids = parse_model_ids(&text);
            let model_present = ids.is_empty()
                || target.model.is_empty()
                || ids.iter().any(|id| id == &target.model);
            if !model_present {
                return json!({
                    "id": target.id,
                    "provider": target.provider,
                    "model": target.model,
                    "ok": false,
                    "latencyMs": latency_ms,
                    "error": format!("Endpoint does not list model '{}'.", target.model),
                    "checkedAt": checked_at,
                });
            }
            record(true);
            json!({
                "id": target.id,
                "provider": target.provider,
                "model": target.model,
                "ok": true,
                "latencyMs": latency_ms,
                "checkedAt": checked_at,
            })
        }
        Err(err) => json!({
            "id": target.id,
            "provider": target.provider,
            "model": target.model,
            "ok": false,
            "latencyMs": started.elapsed().as_millis() as u64,
            "error": cap(&err, 240),
            "checkedAt": checked_at,
        }),
    }
}

fn build_freechain_targets(ctx: &Ctx) -> Vec<ProbeTarget> {
    let settings = &ctx.settings;
    let disabled: HashSet<String> = settings["freeChainDisabled"]
        .as_array()
        .map(|arr| arr.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
        .unwrap_or_default();

    let mut built: Vec<ProbeTarget> = Vec::new();
    let primary_provider = settings["provider"].as_str().unwrap_or("").trim();
    let primary_model = settings["model"].as_str().unwrap_or("").trim();
    if let Some(info) = crate::providers::resolve(settings, primary_provider) {
        // Free OpenCode models run through the local CLI and are never probed over HTTP.
        let free_opencode = info.id == "opencode"
            && opencode_free_by_catalog(ctx, primary_model);
        if !free_opencode && !info.base_url.trim().is_empty() && !primary_model.is_empty() {
            let credential = resolved_key(&ctx.settings, &ctx.keyring, &info.id);
            built.push(ProbeTarget {
                id: "primary".into(),
                provider: info.id.clone(),
                model: primary_model.to_owned(),
                base_url: info.base_url,
                api_key: credential.as_ref().map(|credential| credential.value.clone()),
                credential_source: credential
                    .as_ref()
                    .map(|credential| credential.source)
                    .unwrap_or(crate::providers::CredentialSource::None),
                credential_store: Some(ctx.credential_store.clone()),
                key_required: info.key_required,
            });
        }
    }
    // The OpenRouter free fallback target derives its model only from the runtime catalog's
    // provider metadata; without a catalog-declared free model it is not added.
    if let Some(free_model) = ctx.model_catalog.first_free_model("openrouter")
        && !(primary_provider == "openrouter" && primary_model == free_model)
    {
        let base_url = crate::providers::resolve(settings, "openrouter")
            .map(|info| info.base_url)
            .unwrap_or_default();
        let credential = resolved_key(&ctx.settings, &ctx.keyring, "openrouter");
        built.push(ProbeTarget {
            id: "openrouter-free".into(),
            provider: "openrouter".into(),
            model: free_model,
            base_url,
            api_key: credential.as_ref().map(|credential| credential.value.clone()),
            credential_source: credential
                .as_ref()
                .map(|credential| credential.source)
                .unwrap_or(crate::providers::CredentialSource::None),
            credential_store: Some(ctx.credential_store.clone()),
            key_required: true,
        });
    }
    let local_model = settings["localModel"].as_str().unwrap_or("").trim();
    let local_base = settings["localEndpoint"]
        .as_str()
        .map(str::trim)
        .unwrap_or("");
    if !local_model.is_empty() && !local_base.is_empty() {
        let credential = resolved_key(&ctx.settings, &ctx.keyring, "local");
        built.push(ProbeTarget {
            id: "local".into(),
            provider: "local".into(),
            model: local_model.to_owned(),
            base_url: crate::local::r2::openai_base_url(local_base),
            api_key: credential.as_ref().map(|credential| credential.value.clone()),
            credential_source: credential
                .as_ref()
                .map(|credential| credential.source)
                .unwrap_or(crate::providers::CredentialSource::None),
            credential_store: Some(ctx.credential_store.clone()),
            key_required: false,
        });
    }

    let order: Vec<String> = settings["freeChainOrder"]
        .as_array()
        .map(|arr| arr.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
        .unwrap_or_default();
    let mut ordered = Vec::new();
    for id in &order {
        if disabled.contains(id) {
            continue;
        }
        if let Some(pos) = built.iter().position(|t| t.id == *id) {
            ordered.push(built.remove(pos));
        }
    }
    for t in built {
        if !disabled.contains(&t.id) {
            ordered.push(t);
        }
    }
    ordered
}

fn freechain_health(ctx: &Ctx) -> Value {
    let targets = build_freechain_targets(ctx);
    let results: Vec<Value> = std::thread::scope(|scope| {
        let handles: Vec<_> = targets
            .iter()
            .map(|target| scope.spawn(move || normalize_freechain_row(probe_openai_target(target))))
            .collect();
        handles.into_iter().filter_map(|h| h.join().ok()).collect()
    });
    json!({ "targets": results })
}

/// Resolves `(provider, model)` from `{ provider, model }` or the alias `{ target: "provider:model" }`.
fn freechain_test_target(data: &Value) -> (String, String) {
    let mut provider = data["provider"].as_str().unwrap_or("").trim().to_owned();
    let mut model = data["model"].as_str().unwrap_or("").trim().to_owned();
    if provider.is_empty() {
        if let Some(target) = data["target"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            match target.split_once(':') {
                Some((p, m)) => {
                    provider = p.trim().to_owned();
                    if model.is_empty() {
                        model = m.trim().to_owned();
                    }
                }
                None => provider = target.to_owned(),
            }
        }
    }
    (provider, model)
}

/// Canonical FreeChain row (`parity-contract-reconciliation` §1.2): guarantees `id`, `provider`,
/// `model`, `label`, `ok`, `status` and `checkedAt` on every health row and test reply.
fn normalize_freechain_row(mut row: Value) -> Value {
    let provider = row["provider"].as_str().unwrap_or("").to_owned();
    let model = row["model"].as_str().unwrap_or("").to_owned();
    let ok = row["ok"].as_bool().unwrap_or(false);
    let has_error = row["error"].as_str().is_some_and(|e| !e.trim().is_empty());
    let id = row["id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{provider}:{model}"));
    let label = if model.is_empty() { provider.clone() } else { format!("{provider}:{model}") };
    let status = if ok {
        "ok"
    } else if has_error {
        "failed"
    } else {
        "unknown"
    };
    if let Some(obj) = row.as_object_mut() {
        obj.insert("id".into(), json!(id));
        obj.entry("label").or_insert(json!(label));
        obj.insert("ok".into(), json!(ok));
        obj.insert("status".into(), json!(status));
        obj.entry("checkedAt").or_insert(json!(now_ms()));
    }
    row
}

fn freechain_test(data: &Value, ctx: &Ctx) -> Value {
    normalize_freechain_row(freechain_test_raw(data, ctx))
}

fn freechain_test_raw(data: &Value, ctx: &Ctx) -> Value {
    freechain_test_raw_with(data, ctx, probe_openai_target)
}

fn freechain_test_raw_with<P>(data: &Value, ctx: &Ctx, probe: P) -> Value
where
    P: FnOnce(&ProbeTarget) -> Value,
{
    let (provider, model) = freechain_test_target(data);
    let (provider, model) = (provider.as_str(), model.as_str());
    let explicit_id = data["id"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let id = explicit_id.unwrap_or_else(|| format!("{provider}:{model}"));
    if provider.is_empty() {
        return json!({
            "id": id,
            "provider": provider,
            "model": model,
            "ok": false,
            "error": "provider is required",
        });
    }
    if provider == "opencode" && opencode_free_by_catalog(ctx, model) {
        return json!({
            "id": id,
            "provider": provider,
            "model": model,
            "ok": false,
            "error": OPENCODE_FREE_NO_HTTP,
        });
    }
    let info = crate::providers::resolve(&ctx.settings, provider);
    let (base_url, key_required) = match info {
        Some(i) => (i.base_url, i.key_required),
        None if provider == "local" => (
            crate::local::r2::openai_base_url(
                ctx.settings["localEndpoint"].as_str().unwrap_or(""),
            ),
            false,
        ),
        None => {
            return json!({
                "id": id,
                "provider": provider,
                "model": model,
                "ok": false,
                "error": format!("Unknown provider '{provider}'"),
            });
        }
    };
    let credential = resolved_key(&ctx.settings, &ctx.keyring, provider);
    let target = ProbeTarget {
        id,
        provider: provider.to_owned(),
        model: model.to_owned(),
        base_url,
        api_key: credential.as_ref().map(|credential| credential.value.clone()),
        credential_source: credential
            .as_ref()
            .map(|credential| credential.source)
            .unwrap_or(crate::providers::CredentialSource::None),
        credential_store: Some(ctx.credential_store.clone()),
        key_required,
    };
    probe(&target)
}

// ---------------------------------------------------------------------------------------------
// Provider model discovery (`ada.provider.models`, GET <base>/models, 15s timeout)
// ---------------------------------------------------------------------------------------------

/// Extracts sorted, deduplicated model IDs from an OpenAI-compatible `/models` JSON body.
pub fn parse_model_ids(body_text: &str) -> Vec<String> {
    crate::models::parse_model_ids(body_text)
}

/// `ada.provider.models`: refreshes one provider's ids (and, for ids the endpoint returned, model
/// metadata) from the provider endpoint; the public metadata catalog never supplies ids by itself.
/// Updates the local cache and returns the reply the views receive. Without a stored key for a
/// key-required provider it returns an explicit error and an empty list without network.
fn provider_models(data: &Value, ctx: &Ctx) -> Value {
    let provider = data["provider"]
        .as_str()
        .or_else(|| data["providerId"].as_str())
        .unwrap_or("")
        .trim();
    if provider.is_empty() {
        return json!({ "provider": provider, "models": [], "error": "provider is required" });
    }
    let base_override = data["baseUrl"]
        .as_str()
        .map(str::trim)
        .filter(|url| !url.is_empty());
    let keyring = ctx.keyring.as_ref().ok().map(|ring| ring.as_ref());
    crate::models::refresh_provider(
        &ctx.settings,
        keyring,
        &ctx.data_dir,
        provider,
        base_override,
    )
    .to_json()
}

// ---------------------------------------------------------------------------------------------
// Usage CSV export (`ada.usage.exportCsv`)
// ---------------------------------------------------------------------------------------------

/// `ada.usage.exportCsv`: returns the CSV text and the data-row count and never writes to disk.
/// The UI saves through the token-gated `ada.fs.pickSave` → `ada.fs.writeText` flow, so no
/// caller-supplied path is honoured here.
fn usage_export_csv(data: &Value, ctx: &Ctx) -> Value {
    let scope = data["scope"].as_str().unwrap_or("all").trim();
    let (csv, rows) = if let Some(rows) = data["rows"].as_array() {
        let n = rows.iter().filter(|r| r.is_object()).count();
        (crate::usage::format_rows_csv(rows), n)
    } else {
        match Store::open(&ctx.database)
            .and_then(|store| crate::usage::spend_summary(&store, &ctx.settings, now_ms()))
        {
            Ok(summary) => {
                let csv = crate::usage::format_summary_csv(&summary, scope);
                let n = csv_data_rows(&csv);
                (csv, n)
            }
            Err(err) => {
                return json!({ "ok": false, "saved": false, "error": format!("Cannot read usage: {err}") });
            }
        }
    };
    json!({ "ok": true, "csv": csv, "rows": rows, "saved": false })
}

/// Number of data lines (header excluded) in a CSV body.
fn csv_data_rows(csv: &str) -> usize {
    csv.lines().filter(|l| !l.trim().is_empty()).count().saturating_sub(1)
}

