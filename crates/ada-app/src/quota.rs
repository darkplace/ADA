//! The quota windows no billing API exposes, read from each provider's own CLI or key
//! (`src/main/quota.ts` in the legacy).
//!
//! * Antigravity publishes its windows through its own CLI
//!   (`agy --print=/usage --output-format json`): the command runs as its client runs it, never
//!   reimplemented, and its credential is never read.
//! * Claude Code answers with the OAuth session its CLI keeps in `~/.claude/.credentials.json`;
//!   an expired session is refreshed and the rotated token written back, so the CLI stays signed
//!   in.
//! * Codex answers with the session its CLI keeps in `~/.codex/auth.json`; Grok Build (runtime id
//!   `cursor`) with the credential OpenChamber or its own CLI keeps (or `CURSOR_TOKEN_FILE` names),
//!   refreshing its JWT; Command Code with its key and the same API its CLI asks; OpenCode Go with
//!   the keys its CLI keeps.
//! * Each provider is cached separately: five minutes a success and thirty seconds a failure.
//! * A missing CLI or a failed probe comes back as `error`, never thrown, and the last answer is
//!   kept until it expires.
//!
//! Status queries only: no generation call and no spend.
use std::{
    collections::HashMap,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Mutex,
    time::{Duration, Instant},
};

use serde::Serialize;
use serde_json::Value;

/// The Usage panel's command that answers with this table (`ada.quotas.probe`).
pub const PROBE: &str = "ada.quotas.probe";
/// How long a good answer stays cached.
pub const CACHE_MS: i64 = 5 * 60 * 1000;
/// How long a failure stays cached: the panel retries soon without punishing the provider.
pub const FAILURE_MS: i64 = 30 * 1000;
/// The deadline of each CLI run and each request, as the legacy sets it.
pub const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_BODY: usize = 4 * 1024 * 1024;

const COMMANDCODE_API: &str = "https://api.commandcode.ai";
const COMMANDCODE_WHOAMI: &str = "/alpha/whoami?limits=1";
const CODEX_USAGE_URL: &str = "https://chatgpt.com/backend-api/wham/usage";
const OPENCODE_GO_USAGE_URL: &str = "https://opencode.ai/zen/go/v1/usage";
const CLAUDE_CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
const CLAUDE_TOKEN_URL: &str = "https://platform.claude.com/v1/oauth/token";
const CLAUDE_USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
const CLAUDE_USER_AGENT: &str = "claude-cli/2.1.296";
const CURSOR_USAGE_URL: &str = "https://api2.cursor.sh/aiserver.v1.DashboardService/GetCurrentPeriodUsage";
const CURSOR_PLAN_URL: &str = "https://api2.cursor.sh/aiserver.v1.DashboardService/GetPlanInfo";
const CURSOR_REFRESH_URL: &str = "https://api2.cursor.sh/oauth/token";
const CURSOR_CLIENT_ID: &str = "KbZUR41cY7W6zRSdpSUJ7I7mLYBKOCmB";

/// The providers and the label the panel shows, in the legacy's order.
const PROVIDERS: [(&str, &str); 6] = [
    ("antigravity", "Google Antigravity"),
    ("claude", "Claude Code"),
    ("codex", "OpenAI Codex"),
    ("cursor", "Grok Build"),
    ("opencode-go", "OpenCode Go"),
    ("commandcode", "Command Code"),
];

/// One window the provider publishes (`QuotaWindow` in the legacy).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaWindow {
    /// The provider's own label: `5h`, `weekly`, `monthly`...
    pub window: String,
    /// 0..1 remaining, as the provider reports it.
    pub remaining: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reset_at: Option<String>,
}

/// A group of windows, the provider's model family (`QuotaGroup` in the legacy).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QuotaGroup {
    pub name: String,
    pub windows: Vec<QuotaWindow>,
}

/// One provider's quota (`ProviderQuota` in the legacy): its groups or the reason there are
/// none.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderQuota {
    pub provider: String,
    pub label: String,
    pub groups: Vec<QuotaGroup>,
    pub checked_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Everything a provider touches outside the process. Tests pass fake versions: no test opens
/// the keyring or talks to a service.
pub struct Io<'a> {
    /// The probe's clock, in milliseconds.
    pub now: i64,
    /// `~`, absent when the environment does not declare it.
    pub home: Option<PathBuf>,
    /// Whether a candidate exists: the CLI that is about to run.
    pub exists: Box<dyn Fn(&Path) -> bool + Sync + 'a>,
    /// The process variables (`AGY_BIN`).
    pub env: Box<dyn Fn(&str) -> Option<String> + Sync + 'a>,
    /// Runs a CLI without a shell and returns its output, or the reason it failed.
    pub exec: Box<dyn Fn(&Path, &[&str]) -> Result<String, String> + Sync + 'a>,
    /// A GET with headers: the HTTP status and the body.
    pub get: Box<dyn Fn(&str, &[(&str, String)]) -> Result<(u16, String), String> + Sync + 'a>,
    /// A POST with headers and a body already encoded (form or JSON): the status and the answer.
    pub post: Box<dyn Fn(&str, &[(&str, String)], &str) -> Result<(u16, String), String> + Sync + 'a>,
    /// Waits between two attempts, as the legacy waits before re-reading a rotated token.
    pub sleep: Box<dyn Fn(u64) + Sync + 'a>,
    /// The shared credential resolver for one provider (value + non-secret source).
    pub key: Box<dyn Fn(&str) -> Option<crate::providers::ResolvedCredential> + Sync + 'a>,
    /// Shared credential facts, when the probe runs inside the shell's host.
    pub credential_store: Option<crate::providers::CredentialStore>,
}

impl<'a> Io<'a> {
    /// The real environment: the clock, `HOME`, the variables, the commands and the network.
    pub fn real(
        now: i64,
        credential_store: Option<crate::providers::CredentialStore>,
        key: Box<
            dyn Fn(&str) -> Option<crate::providers::ResolvedCredential> + Sync + 'a,
        >,
    ) -> Io<'a> {
        Io {
            now,
            home: std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|home| home.is_absolute()),
            exists: Box::new(|path| path.is_file()),
            env: Box::new(env_var),
            exec: Box::new(run_cli),
            get: Box::new(http_get),
            post: Box::new(http_post),
            sleep: Box::new(|millis| std::thread::sleep(Duration::from_millis(millis))),
            key,
            credential_store,
        }
    }
}

fn env_var(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// The probe's clock, in milliseconds since the epoch.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

/// A CLI with a deadline: past `TIMEOUT` it is killed and the probe fails, as in the legacy.
fn run_cli(program: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    crate::platform::process::hide_console_window(&mut command);
    let mut child = command
        .spawn()
        .map_err(|_| "the CLI could not be started".to_owned())?;
    let stdout = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(pipe) = stdout {
            let _ = pipe.take(MAX_BODY as u64).read_to_string(&mut text);
        }
        text
    });
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let text = reader.join().unwrap_or_default();
                return if status.success() {
                    Ok(text)
                } else {
                    Err(format!("the CLI exited {}", status.code().unwrap_or(-1)))
                };
            }
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("the CLI timed out".to_owned());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(error) => return Err(error.to_string()),
        }
    }
}

/// A GET with the legacy's deadline. The body is read on error responses too, because Command
/// Code explains there why it rejects the key.
fn http_get(url: &str, headers: &[(&str, String)]) -> Result<(u16, String), String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into();
    let mut request = agent.get(url);
    for (name, value) in headers {
        request = request.header(*name, value);
    }
    let mut response = request.call().map_err(|error| match error {
        ureq::Error::Timeout(_) => "the request timed out".to_owned(),
        _ => "the request failed".to_owned(),
    })?;
    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .with_config()
        .limit(MAX_BODY as u64)
        .read_to_string()
        .unwrap_or_default();
    Ok((status, body))
}

/// A POST with the legacy's deadline and the body already encoded: the OAuth refreshes and
/// Grok Build's dashboard ask this way, and both read the status to decide.
fn http_post(url: &str, headers: &[(&str, String)], body: &str) -> Result<(u16, String), String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into();
    let mut request = agent.post(url);
    for (name, value) in headers {
        request = request.header(*name, value);
    }
    let mut response = request.send(body).map_err(|error| match error {
        ureq::Error::Timeout(_) => "the request timed out".to_owned(),
        _ => "the request failed".to_owned(),
    })?;
    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .with_config()
        .limit(MAX_BODY as u64)
        .read_to_string()
        .unwrap_or_default();
    Ok((status, body))
}

// ---- Normalization ----------------------------------------------------------------------------

/// A clamped 0..1, from a number or a numeric string.
fn fraction(value: Option<&Value>) -> Option<f64> {
    let value = value?;
    let number = match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) if !text.trim().is_empty() => text.trim().parse::<f64>().ok(),
        _ => None,
    }?;
    number.is_finite().then(|| number.clamp(0.0, 1.0))
}

/// A finite number, from a number or a numeric string (proto-JSON writes int64s as strings).
fn number(value: Option<&Value>) -> Option<f64> {
    let value = value?;
    let number = match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) if !text.trim().is_empty() => text.trim().parse::<f64>().ok(),
        _ => None,
    }?;
    number.is_finite().then_some(number)
}

/// Non-empty text.
fn text(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// A timestamp as ISO: seconds, milliseconds or a date already written.
fn iso_at(value: Option<&Value>) -> Option<String> {
    if let Some(text) = value.and_then(Value::as_str)
        && text.trim().chars().all(|c| c.is_ascii_digit())
    {
        return iso_epoch(number(value)?);
    }
    if let Some(text) = value.and_then(Value::as_str) {
        return chrono::DateTime::parse_from_rfc3339(text.trim())
            .ok()
            .map(|at| at.to_utc().to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
    }
    iso_epoch(number(value)?)
}

fn iso_epoch(number: f64) -> Option<String> {
    if !number.is_finite() || number <= 0.0 {
        return None;
    }
    let millis = if number < 1e12 { number * 1000.0 } else { number };
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(millis as i64)
        .map(|at| at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
}

/// A `used_percent` as the remaining share.
fn percent_remaining(used: f64) -> f64 {
    (1.0 - used / 100.0).clamp(0.0, 1.0)
}

// ---- Antigravity ------------------------------------------------------------------------------

/// `parseQuota`: the groups of `agy --print=/usage --output-format json`.
pub fn parse_quota(stdout: &str) -> Result<Vec<QuotaGroup>, String> {
    let parsed: Value = serde_json::from_str(stdout).map_err(|_| "agy returned no quota groups".to_owned())?;
    let raw = parsed
        .pointer("/command/data/groups")
        .and_then(Value::as_array)
        .filter(|groups| !groups.is_empty())
        .ok_or_else(|| "agy returned no quota groups".to_owned())?;
    Ok(raw
        .iter()
        .map(|group| {
            let windows = group
                .get("buckets")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|bucket| {
                    let remaining = fraction(bucket.get("remaining_fraction"))
                        .or_else(|| fraction(bucket.get("used_fraction")).map(|used| 1.0 - used))?;
                    Some(QuotaWindow {
                        window: text(bucket.get("window")).unwrap_or_else(|| "unknown".to_owned()),
                        remaining,
                        reset_at: text(bucket.get("reset_time")),
                    })
                })
                .collect();
            QuotaGroup {
                name: text(group.get("name")).unwrap_or_else(|| "Quota".to_owned()),
                windows,
            }
        })
        .collect())
}

/// `agyPath`: `AGY_BIN`, `~/.local/bin`, `/usr/local/bin` y `/usr/bin`.
fn agy_path(io: &Io<'_>) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(explicit) = (io.env)("AGY_BIN")
        .map(|path| path.trim().to_owned())
        .filter(|path| !path.is_empty())
    {
        candidates.push(PathBuf::from(explicit));
    }
    if let Some(home) = &io.home {
        candidates.push(home.join(".local/bin/agy"));
    }
    candidates.push(PathBuf::from("/usr/local/bin/agy"));
    candidates.push(PathBuf::from("/usr/bin/agy"));
    candidates.into_iter().find(|path| (io.exists)(path))
}

fn antigravity(io: &Io<'_>) -> Result<(Vec<QuotaGroup>, Option<String>), String> {
    let executable = agy_path(io).ok_or_else(|| "agy CLI not found".to_owned())?;
    let stdout = (io.exec)(&executable, &["--print=/usage", "--output-format", "json"])
        .map_err(|_| "agy usage unavailable".to_owned())?;
    parse_quota(&stdout).map(|groups| (groups, None))
}

// ---- Claude -----------------------------------------------------------------------------------

/// The OAuth session Claude Code keeps in `~/.claude/.credentials.json`, under `claudeAiOauth`.
#[derive(Clone)]
struct ClaudeOauth {
    /// The object as the file has it, so a rotated write keeps whatever else it carries.
    fields: Value,
    access_token: Option<String>,
    refresh_token: Option<String>,
    expires_at: Option<i64>,
    subscription_type: Option<String>,
}

impl ClaudeOauth {
    fn parse(value: &Value) -> Self {
        Self {
            fields: value.clone(),
            access_token: text(value.get("accessToken")),
            refresh_token: text(value.get("refreshToken")),
            expires_at: number(value.get("expiresAt")).map(|at| at as i64),
            subscription_type: text(value.get("subscriptionType")),
        }
    }

    /// The object the file keeps, with the tokens as they are now.
    fn document(&self) -> Value {
        let mut object = self.fields.as_object().cloned().unwrap_or_default();
        if let Some(token) = &self.access_token {
            object.insert("accessToken".to_owned(), Value::String(token.clone()));
        }
        if let Some(token) = &self.refresh_token {
            object.insert("refreshToken".to_owned(), Value::String(token.clone()));
        }
        if let Some(expires) = self.expires_at {
            object.insert("expiresAt".to_owned(), Value::from(expires));
        }
        Value::Object(object)
    }

    /// Whether the token is inside the minute before its expiry, as the legacy refreshes it.
    fn expiring(&self, now: i64) -> bool {
        self.expires_at
            .is_some_and(|at| at > 0 && now > at - 60_000)
    }
}

/// `readClaudeOauth`: the CLI's own session, as its credentials file keeps it.
fn read_claude_oauth(home: Option<&Path>) -> Option<ClaudeOauth> {
    let raw = std::fs::read_to_string(home?.join(".claude/.credentials.json")).ok()?;
    let document: Value = serde_json::from_str(&raw).ok()?;
    let oauth = document.get("claudeAiOauth")?;
    oauth.is_object().then(|| ClaudeOauth::parse(oauth))
}

/// The rotated token lands in the CLI's own file, so Claude Code stays signed in. A failed write
/// leaves the fresh token serving this request, as in the legacy.
fn write_claude_oauth(home: Option<&Path>, oauth: &ClaudeOauth) {
    let Some(home) = home else { return };
    let path = home.join(".claude/.credentials.json");
    let Ok(raw) = std::fs::read_to_string(&path) else { return };
    let Ok(mut document) = serde_json::from_str::<Value>(&raw) else { return };
    let Some(object) = document.as_object_mut() else { return };
    object.insert("claudeAiOauth".to_owned(), oauth.document());
    let Ok(body) = serde_json::to_string_pretty(&document) else { return };
    let _ = std::fs::write(&path, body);
}

/// `refreshClaude`: refresh the CLI's own OAuth session and write the rotated tokens back.
fn refresh_claude(io: &Io<'_>, oauth: &ClaudeOauth) -> Option<ClaudeOauth> {
    let refresh = oauth.refresh_token.as_deref()?;
    let body = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("grant_type", "refresh_token")
        .append_pair("refresh_token", refresh)
        .append_pair("client_id", CLAUDE_CLIENT_ID)
        .finish();
    let headers = [
        ("content-type", "application/x-www-form-urlencoded".to_owned()),
        ("user-agent", CLAUDE_USER_AGENT.to_owned()),
    ];
    let (status, raw) = (io.post)(CLAUDE_TOKEN_URL, &headers, &body).ok()?;
    if !(200..300).contains(&status) {
        return None;
    }
    let answer: Value = serde_json::from_str(&raw).ok()?;
    let access = text(answer.get("access_token"))?;
    let seconds = number(answer.get("expires_in")).unwrap_or(3_600.0);
    let next = ClaudeOauth {
        fields: oauth.fields.clone(),
        access_token: Some(access),
        refresh_token: text(answer.get("refresh_token")).or_else(|| oauth.refresh_token.clone()),
        expires_at: Some(io.now + (seconds * 1_000.0) as i64),
        subscription_type: oauth.subscription_type.clone(),
    };
    write_claude_oauth(io.home.as_deref(), &next);
    Some(next)
}

/// `parseClaudeUsage`: percent used → remaining, one group per model family.
pub fn parse_claude_usage(payload: &Value) -> Vec<QuotaGroup> {
    let window = |label: &str, value: Option<&Value>| -> Option<QuotaWindow> {
        let value = value.filter(|value| value.is_object())?;
        let used = value.get("utilization").and_then(Value::as_f64)?;
        Some(QuotaWindow {
            window: label.to_owned(),
            remaining: percent_remaining(used),
            reset_at: value.get("resets_at").and_then(Value::as_str).map(str::to_owned),
        })
    };
    let windows: Vec<QuotaWindow> = [("five_hour", "5h"), ("seven_day", "weekly")]
        .iter()
        .filter_map(|(key, label)| window(label, payload.get(*key)))
        .collect();
    let mut groups = Vec::new();
    if !windows.is_empty() {
        groups.push(QuotaGroup {
            name: "Claude Code".to_owned(),
            windows,
        });
    }
    for (key, name) in [
        ("seven_day_sonnet", "Claude Sonnet"),
        ("seven_day_opus", "Claude Opus"),
    ] {
        if let Some(window) = window("weekly", payload.get(key)) {
            groups.push(QuotaGroup {
                name: name.to_owned(),
                windows: vec![window],
            });
        }
    }
    groups
}

fn fetch_claude_usage(io: &Io<'_>, oauth: &ClaudeOauth) -> Result<Vec<QuotaGroup>, String> {
    let token = oauth
        .access_token
        .as_deref()
        .ok_or_else(|| "no token".to_owned())?;
    let headers = [
        ("authorization", format!("Bearer {token}")),
        ("anthropic-beta", "oauth-2025-04-20".to_owned()),
        ("content-type", "application/json".to_owned()),
        ("user-agent", CLAUDE_USER_AGENT.to_owned()),
    ];
    let (status, body) = (io.get)(CLAUDE_USAGE_URL, &headers)?;
    if !(200..300).contains(&status) {
        return Err(status.to_string());
    }
    let payload: Value = serde_json::from_str(&body).map_err(|_| "invalid payload".to_owned())?;
    let groups = parse_claude_usage(&payload);
    if groups.is_empty() {
        return Err("no windows".to_owned());
    }
    Ok(groups)
}

fn claude(io: &Io<'_>) -> Result<(Vec<QuotaGroup>, Option<String>), String> {
    let mut oauth = read_claude_oauth(io.home.as_deref())
        .filter(|oauth| oauth.access_token.is_some())
        .ok_or_else(|| "No Claude Code session on this machine".to_owned())?;
    if oauth.expiring(io.now) {
        oauth = refresh_claude(io, &oauth)
            .ok_or_else(|| "Claude Code session expired; sign in again".to_owned())?;
    }
    let finish = |groups: Vec<QuotaGroup>, oauth: &ClaudeOauth| (groups, oauth.subscription_type.clone());
    match fetch_claude_usage(io, &oauth) {
        Ok(groups) => Ok(finish(groups, &oauth)),
        Err(_) => {
            // Claude Code may rotate the same token at the same moment: read its file again and
            // retry once, as the legacy does.
            (io.sleep)(1_200);
            if let Some(again) =
                read_claude_oauth(io.home.as_deref()).filter(|oauth| oauth.access_token.is_some())
            {
                oauth = again;
            }
            if oauth.expiring(io.now)
                && let Some(refreshed) = refresh_claude(io, &oauth)
            {
                oauth = refreshed;
            }
            match fetch_claude_usage(io, &oauth) {
                Ok(groups) => Ok(finish(groups, &oauth)),
                Err(_) => Err("Claude usage unavailable (session may need /login)".to_owned()),
            }
        }
    }
}

// ---- Codex ------------------------------------------------------------------------------------

struct CodexAuth {
    access: String,
    account_id: Option<String>,
}

/// The session Codex's CLI keeps in `~/.codex/auth.json`. Without it there is nothing to ask.
fn codex_auth(home: Option<&Path>) -> Option<CodexAuth> {
    let raw = std::fs::read_to_string(home?.join(".codex/auth.json")).ok()?;
    let document: Value = serde_json::from_str(&raw).ok()?;
    let access = text(document.pointer("/tokens/access_token"))
        .or_else(|| text(document.get("OPENAI_API_KEY")))?;
    Some(CodexAuth {
        access,
        account_id: text(document.pointer("/tokens/account_id")),
    })
}

/// `parseCodexUsage`: `used_percent` per window, with its label and its reset.
pub fn parse_codex_usage(payload: &Value) -> Vec<QuotaGroup> {
    let mut windows = Vec::new();
    for key in ["primary_window", "secondary_window"] {
        let Some(window) = payload.pointer("/rate_limit").and_then(|rate| rate.get(key)) else {
            continue;
        };
        let Some(used) = number(window.get("used_percent")) else {
            continue;
        };
        let seconds = number(window.get("limit_window_seconds")).unwrap_or(0.0);
        let label = if (seconds - 18_000.0).abs() < 1.0 {
            "5h".to_owned()
        } else if (seconds - 604_800.0).abs() < 1.0 {
            "weekly".to_owned()
        } else if seconds > 0.0 {
            format!("{}h", (seconds / 3600.0).round() as i64)
        } else {
            "window".to_owned()
        };
        windows.push(QuotaWindow {
            window: label,
            remaining: percent_remaining(used),
            reset_at: iso_at(window.get("reset_at")),
        });
    }
    if windows.is_empty() {
        return Vec::new();
    }
    let plan = text(payload.get("plan_type"));
    vec![QuotaGroup {
        name: plan.map_or_else(|| "ChatGPT".to_owned(), |plan| format!("ChatGPT · {plan}")),
        windows,
    }]
}

fn codex(io: &Io<'_>) -> Result<(Vec<QuotaGroup>, Option<String>), String> {
    let unavailable = || "OpenAI usage unavailable (session may need a refresh)".to_owned();
    let auth = codex_auth(io.home.as_deref()).ok_or_else(|| "No Codex session on this machine".to_owned())?;
    let mut headers: Vec<(&str, String)> = vec![
        ("authorization", format!("Bearer {}", auth.access)),
        ("user-agent", "codex-cli/0.166.0".to_owned()),
        ("accept", "application/json".to_owned()),
    ];
    if let Some(account) = auth.account_id {
        headers.push(("chatgpt-account-id", account));
    }
    let (status, body) = (io.get)(CODEX_USAGE_URL, &headers).map_err(|_| unavailable())?;
    if status != 200 {
        return Err(unavailable());
    }
    let payload: Value = serde_json::from_str(&body).map_err(|_| unavailable())?;
    let groups = parse_codex_usage(&payload);
    if groups.is_empty() {
        return Err(unavailable());
    }
    let plan = text(payload.get("plan_type"));
    Ok((groups, plan))
}

// ---- Cursor (Grok Build runtime id) ----------------------------------------------------------

struct CursorAuth {
    access_token: Option<String>,
    refresh_token: Option<String>,
}

/// `readCursorAuth`: the credential OpenChamber already manages, the CLI's own, or one the
/// environment points at.
fn read_cursor_auth(io: &Io<'_>) -> Option<CursorAuth> {
    let mut paths: Vec<PathBuf> = Vec::new();
    if let Some(path) = (io.env)("CURSOR_TOKEN_FILE")
        .map(|path| path.trim().to_owned())
        .filter(|path| !path.is_empty())
    {
        paths.push(PathBuf::from(path));
    }
    if let Some(home) = &io.home {
        paths.push(home.join(".config/openchamber/quota/cursor.json"));
        paths.push(home.join(".cursor/auth.json"));
    }
    for path in paths {
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(document) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        let access_token = text(document.get("accessToken"));
        let refresh_token = text(document.get("refreshToken"));
        if access_token.is_some() || refresh_token.is_some() {
            return Some(CursorAuth {
                access_token,
                refresh_token,
            });
        }
    }
    let variable = |name: &str| (io.env)(name).filter(|value| !value.is_empty());
    let access_token = variable("CURSOR_TOKEN").or_else(|| variable("CURSOR_ACCESS_TOKEN"));
    let refresh_token = variable("CURSOR_REFRESH_TOKEN");
    (access_token.is_some() || refresh_token.is_some()).then_some(CursorAuth {
        access_token,
        refresh_token,
    })
}

/// `cursorExpiry`: the `exp` of the JWT, in milliseconds, when the token carries one.
fn cursor_expiry(token: Option<&str>) -> Option<i64> {
    use base64::Engine as _;
    let payload = token?.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    let document: Value = serde_json::from_slice(&bytes).ok()?;
    document.get("exp").and_then(Value::as_f64).map(|exp| (exp * 1_000.0) as i64)
}

/// `cursorAccessToken`: the dashboard's token, refreshed when the JWT is about to expire.
fn cursor_access_token(io: &Io<'_>, auth: &CursorAuth) -> Option<String> {
    let expiry = cursor_expiry(auth.access_token.as_deref());
    if let (Some(token), Some(expiry)) = (&auth.access_token, expiry)
        && expiry - io.now > 5 * 60_000
    {
        return Some(token.clone());
    }
    let Some(refresh) = auth.refresh_token.as_deref() else {
        return auth.access_token.clone();
    };
    let body = serde_json::json!({
        "grant_type": "refresh_token",
        "client_id": CURSOR_CLIENT_ID,
        "refresh_token": refresh,
    })
    .to_string();
    let headers = [("content-type", "application/json".to_owned())];
    let (status, raw) = (io.post)(CURSOR_REFRESH_URL, &headers, &body).ok()?;
    if !(200..300).contains(&status) {
        return None;
    }
    let answer: Value = serde_json::from_str(&raw).ok()?;
    if answer.get("shouldLogout") == Some(&Value::Bool(true)) {
        return None;
    }
    text(answer.get("access_token"))
}

fn cursor_post(io: &Io<'_>, url: &str, token: &str) -> Option<Value> {
    let headers = [
        ("authorization", format!("Bearer {token}")),
        ("content-type", "application/json".to_owned()),
        ("connect-protocol-version", "1".to_owned()),
    ];
    let (status, raw) = (io.post)(url, &headers, "{}").ok()?;
    if !(200..300).contains(&status) {
        return None;
    }
    serde_json::from_str(&raw).ok()
}

/// A percent used as the panel's window.
fn percent_window(used: Option<f64>, reset_at: Option<&str>, label: &str) -> Option<QuotaWindow> {
    Some(QuotaWindow {
        window: label.to_owned(),
        remaining: percent_remaining(used?),
        reset_at: reset_at.map(str::to_owned),
    })
}

/// `parseCursorUsage`: the dashboard's percentages as the panel's windows.
pub fn parse_cursor_usage(usage: &Value, plan: Option<&Value>) -> Vec<QuotaGroup> {
    let plan_info = plan.and_then(|plan| plan.get("planInfo"));
    let plan_usage = usage.get("planUsage");
    let spend = usage.get("spendLimitUsage");
    let billing = usage
        .get("billingCycleEnd")
        .filter(|value| !value.is_null())
        .or_else(|| plan_info.and_then(|info| info.get("billingCycleEnd")));
    let reset_at = iso_at(billing);
    let mut windows = Vec::new();
    for (key, label) in [
        ("totalPercentUsed", "weekly"),
        ("autoPercentUsed", "auto"),
        ("apiPercentUsed", "api"),
    ] {
        if let Some(window) = percent_window(
            number(plan_usage.and_then(|usage| usage.get(key))),
            reset_at.as_deref(),
            label,
        ) {
            windows.push(window);
        }
    }
    let limit = number(plan_usage.and_then(|usage| usage.get("limit")));
    let remaining = number(plan_usage.and_then(|usage| usage.get("remaining")));
    if let (Some(limit), Some(remaining)) = (limit, remaining)
        && limit > 0.0
        && let Some(window) = percent_window(
            Some((limit - remaining) / limit * 100.0),
            reset_at.as_deref(),
            "plan",
        )
    {
        windows.push(window);
    }
    let on_demand_limit = number(spend.and_then(|spend| spend.get("individualLimit")))
        .or_else(|| number(spend.and_then(|spend| spend.get("pooledLimit"))));
    let on_demand_remaining = number(spend.and_then(|spend| spend.get("individualRemaining")))
        .or_else(|| number(spend.and_then(|spend| spend.get("pooledRemaining"))));
    if let (Some(limit), Some(remaining)) = (on_demand_limit, on_demand_remaining)
        && limit > 0.0
        && let Some(window) = percent_window(
            Some((limit - remaining) / limit * 100.0),
            reset_at.as_deref(),
            "on-demand",
        )
    {
        windows.push(window);
    }
    if windows.is_empty() {
        Vec::new()
    } else {
        vec![QuotaGroup {
            name: "Grok Build".to_owned(),
            windows,
        }]
    }
}

fn cursor(io: &Io<'_>) -> Result<(Vec<QuotaGroup>, Option<String>), String> {
    let unavailable = || "Grok Build usage is unavailable".to_owned();
    let auth = read_cursor_auth(io).ok_or_else(|| "No Grok Build session was found on this machine".to_owned())?;
    let access = cursor_access_token(io, &auth)
        .ok_or_else(|| "The Grok Build session has expired; sign in again".to_owned())?;
    let (usage, plan) = std::thread::scope(|scope| {
        let usage = scope.spawn(|| cursor_post(io, CURSOR_USAGE_URL, &access));
        let plan = scope.spawn(|| cursor_post(io, CURSOR_PLAN_URL, &access));
        (usage.join().ok().flatten(), plan.join().ok().flatten())
    });
    let usage = usage.ok_or_else(unavailable)?;
    if usage.get("enabled") == Some(&Value::Bool(false)) {
        return Err("No active Grok Build subscription".to_owned());
    }
    let groups = parse_cursor_usage(&usage, plan.as_ref());
    if groups.is_empty() {
        return Err(unavailable());
    }
    let plan_name = text(
        plan.as_ref()
            .and_then(|plan| plan.get("planInfo"))
            .and_then(|info| info.get("planName")),
    );
    Ok((groups, plan_name))
}

// ---- Command Code -----------------------------------------------------------------------------

struct Api {
    status: u16,
    body: Option<Value>,
    error: Option<String>,
}

fn api_message(body: Option<&Value>) -> Option<String> {
    let body = body?;
    body.pointer("/error/message")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| body.get("message").and_then(Value::as_str).map(str::to_owned))
}

/// `commandCodeGet`: a GET against its CLI's API, with the same header its CLI sends.
fn commandcode_get(io: &Io<'_>, path: &str, key: &str) -> Api {
    let headers = [
        ("accept", "application/json".to_owned()),
        ("authorization", format!("Bearer {key}")),
    ];
    match (io.get)(&format!("{COMMANDCODE_API}{path}"), &headers) {
        Ok((status, raw)) => {
            let body = serde_json::from_str::<Value>(&raw).ok().filter(Value::is_object);
            let error = (status >= 400).then(|| {
                api_message(body.as_ref()).unwrap_or_else(|| format!("HTTP {status}"))
            });
            Api {
                status,
                body,
                error,
            }
        }
        Err(error) => Api {
            status: 0,
            body: None,
            error: Some(error),
        },
    }
}

/// The key the CLI keeps in `~/.commandcode/auth.json`, using the shared `apiKey`/`token` reader.
fn commandcode_file_key(home: Option<&Path>) -> Option<String> {
    crate::providers::cli_auth_key_in("commandcode", home?)
}

fn mark_probe(
    io: &Io<'_>,
    provider: &str,
    credential: Option<&crate::providers::ResolvedCredential>,
    accepted: bool,
) {
    let (Some(store), Some(credential)) = (&io.credential_store, credential) else {
        return;
    };
    let fingerprint = crate::providers::credential_fingerprint(
        provider,
        credential.source,
        &credential.value,
    );
    if accepted {
        store.mark_accepted(provider, credential.source, fingerprint);
    } else {
        store.mark_rejected(provider, credential.source, fingerprint);
    }
}

/// `commandCodePlan`: the plans it publishes, by the prefix of their id.
fn commandcode_plan(plan_id: &str) -> Option<(&'static str, f64)> {
    const PLANS: [(&str, &str, f64); 9] = [
        ("individual-goat", "GOAT", 70.0),
        ("individual-go-v1", "Go", 10.0),
        ("individual-pro-v1", "Pro", 80.0),
        ("individual-provider", "Provider", 15.0),
        ("individual-ultra", "Ultra", 300.0),
        ("individual-max", "Max", 150.0),
        ("individual-go", "Go", 10.0),
        ("individual-pro", "Pro", 30.0),
        ("teams-pro", "Teams Pro", 40.0),
    ];
    let normalized = plan_id.to_lowercase().replace('_', "-");
    PLANS
        .iter()
        .find(|(prefix, _, _)| normalized.starts_with(prefix))
        .map(|(_, name, credits)| (*name, *credits))
}

/// The JSON object of an optional value.
fn object(value: Option<&Value>) -> Option<&Value> {
    value.filter(|value| value.is_object())
}

/// `parseCommandCodeApiUsage`: the two rolling caps and the monthly credit, with the plan.
pub fn parse_command_code_usage(
    credits: Option<&Value>,
    subscription: Option<&Value>,
    summary: Option<&Value>,
) -> (Vec<QuotaGroup>, Option<String>) {
    let plan_body = object(subscription.and_then(|value| value.get("data"))).or_else(|| object(subscription));
    let plan = plan_body
        .and_then(|body| text(body.get("planId")))
        .and_then(|id| commandcode_plan(&id));
    let credit_body = object(credits.and_then(|value| value.get("credits"))).or_else(|| object(credits));
    let empty = serde_json::Map::new();
    let limits = object(credits.and_then(|value| value.get("windowLimits")))
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let mut windows = Vec::new();
    for (key, label) in [("fiveHour", "5h"), ("weekly", "weekly")] {
        let Some(window) = limits.get(key) else { continue };
        let used = number(window.get("used"));
        let cap = number(window.get("cap"));
        if let (Some(used), Some(cap)) = (used, cap)
            && cap > 0.0
        {
            windows.push(QuotaWindow {
                window: label.to_owned(),
                remaining: (1.0 - used / cap).clamp(0.0, 1.0),
                reset_at: iso_at(window.get("resetAt")),
            });
        }
    }
    let monthly = number(credit_body.and_then(|body| body.get("monthlyCredits"))).unwrap_or(0.0);
    let purchased = number(credit_body.and_then(|body| body.get("purchasedCredits"))).unwrap_or(0.0);
    let free = number(credit_body.and_then(|body| body.get("freeCredits"))).unwrap_or(0.0);
    let total_remaining = monthly + purchased + free;
    let active = plan_body.and_then(|body| text(body.get("status"))).as_deref() == Some("active");
    let plan_monthly = if active { plan.map_or(0.0, |(_, credits)| credits) } else { 0.0 };
    let pool = plan_monthly.max(monthly) + purchased + free;
    let total_cost = number(summary.and_then(|body| body.get("totalCost"))).unwrap_or(0.0);
    if pool > 0.0 || total_cost > 0.0 {
        windows.push(QuotaWindow {
            window: "monthly".to_owned(),
            remaining: if pool > 0.0 {
                (total_remaining / pool).clamp(0.0, 1.0)
            } else {
                0.0
            },
            reset_at: iso_at(plan_body.and_then(|body| body.get("currentPeriodEnd"))),
        });
    }
    let name = plan.map_or_else(
        || "Command Code".to_owned(),
        |(name, _)| format!("Command Code · {name}"),
    );
    let groups = if windows.is_empty() {
        Vec::new()
    } else {
        vec![QuotaGroup { name, windows }]
    };
    (groups, plan.map(|(name, _)| name.to_owned()))
}

fn commandcode(io: &Io<'_>) -> Result<(Vec<QuotaGroup>, Option<String>), String> {
    let credential = (io.key)("commandcode")
        .filter(|credential| !credential.value.trim().is_empty())
        .or_else(|| {
            commandcode_file_key(io.home.as_deref()).map(|value| {
                crate::providers::ResolvedCredential {
                    value,
                    source: crate::providers::CredentialSource::CliAuth,
                }
            })
        });
    let Some(credential) = credential else {
        return Err("Command Code has no saved key; run cmd login".to_owned());
    };
    let key = credential.value.as_str();
    let rejected = |status: u16| {
        mark_probe(io, "commandcode", Some(&credential), false);
        crate::providers::auth_rejection_message(
            "commandcode",
            credential.source,
            Some(status),
        )
    };
    let who = commandcode_get(io, COMMANDCODE_WHOAMI, key);
    if who.status == 401 || who.status == 403 {
        return Err(rejected(who.status));
    }
    let who_body = who
        .body
        .as_ref()
        .ok_or_else(|| who.error.clone().unwrap_or_else(|| "Command Code usage is unavailable".to_owned()))?;
    let org_id = text(who_body.pointer("/org/id")).unwrap_or_default();
    let query = if org_id.is_empty() {
        String::new()
    } else {
        let encoded: String = url::form_urlencoded::byte_serialize(org_id.as_bytes()).collect();
        format!("?orgId={encoded}")
    };
    let credits = commandcode_get(io, &format!("/alpha/billing/credits{query}"), key);
    let subscription = commandcode_get(io, &format!("/alpha/billing/subscriptions{query}"), key);
    let summary = commandcode_get(io, &format!("/alpha/usage/summary{query}"), key);
    let (groups, plan) = parse_command_code_usage(
        credits.body.as_ref(),
        subscription.body.as_ref(),
        summary.body.as_ref(),
    );
    if groups.is_empty() {
        let rejected_status = [credits.status, subscription.status, summary.status]
            .into_iter()
            .find(|status| *status == 401 || *status == 403);
        return Err(if let Some(status) = rejected_status {
            rejected(status)
        } else {
            credits
                .error
                .or(subscription.error)
                .or(summary.error)
                .unwrap_or_else(|| "Command Code usage is unavailable".to_owned())
        });
    }
    mark_probe(io, "commandcode", Some(&credential), true);
    Ok((groups, plan))
}

// ---- OpenCode Go ------------------------------------------------------------------------------

/// One credential as the database and the file keep it: `type` is `key` in the database and
/// `api` in the file.
fn opencode_credential(id: &str, value: &Value) -> Option<(String, String)> {
    if id != "opencode" && !id.starts_with("opencode-go") {
        return None;
    }
    let kind = value.get("type").and_then(Value::as_str)?;
    if kind != "key" && kind != "api" {
        return None;
    }
    let key = text(value.get("key"))?;
    Some((id.to_owned(), key))
}

fn push_unique(found: &mut Vec<(String, String)>, entry: (String, String)) {
    if !found.iter().any(|(id, _)| *id == entry.0) {
        found.push(entry);
    }
}

/// The credentials of `opencode.db`'s `credential` table, in the order they were added.
fn opencode_db_keys(path: &Path) -> Vec<(String, String)> {
    let Ok(connection) = rusqlite::Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    ) else {
        return Vec::new();
    };
    let Ok(mut statement) = connection
        .prepare("SELECT integration_id, value FROM credential WHERE active = 1 ORDER BY time_created")
    else {
        return Vec::new();
    };
    let Ok(rows) = statement.query_map([], |row| {
        Ok((
            row.get::<_, Option<String>>(0)?,
            row.get::<_, String>(1)?,
        ))
    }) else {
        return Vec::new();
    };
    rows.filter_map(Result::ok)
        .filter_map(|(id, raw)| {
            let value: Value = serde_json::from_str(&raw).ok()?;
            opencode_credential(id.as_deref()?, &value)
        })
        .collect()
}

/// The credentials of `~/.local/share/opencode/auth.json`.
fn opencode_file_keys(path: &Path) -> Vec<(String, String)> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(document) = serde_json::from_str::<Value>(&raw) else {
        return Vec::new();
    };
    let Some(entries) = document.as_object() else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|(id, value)| opencode_credential(id, value))
        .collect()
}

/// `openCodeGoKeys`: the database first and the file after, in the legacy's account order.
fn opencode_go_keys(home: Option<&Path>) -> Vec<(String, String)> {
    let Some(home) = home else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in opencode_db_keys(&home.join(".local/share/opencode/opencode.db")) {
        push_unique(&mut found, entry);
    }
    for entry in opencode_file_keys(&home.join(".local/share/opencode/auth.json")) {
        push_unique(&mut found, entry);
    }
    found.sort_by_key(|(id, _)| match id.as_str() {
        "opencode-go" => 0,
        "opencode-go-2" => 1,
        "opencode-go-3" => 2,
        "opencode" => 3,
        _ => 99,
    });
    found
}

/// `parseOpenCodeGoUsage`: the rolling, weekly and monthly windows of its API.
pub fn parse_opencode_go_usage(payload: &Value) -> Vec<QuotaGroup> {
    let mut windows = Vec::new();
    for (key, label) in [("rolling", "5h"), ("weekly", "weekly"), ("monthly", "monthly")] {
        let Some(entry) = payload.pointer("/usage").and_then(|usage| usage.get(key)) else {
            continue;
        };
        let Some(percent) = number(entry.get("percent")) else {
            continue;
        };
        windows.push(QuotaWindow {
            window: label.to_owned(),
            remaining: percent_remaining(percent),
            reset_at: iso_at(entry.get("resetsAt")),
        });
    }
    if windows.is_empty() {
        return Vec::new();
    }
    vec![QuotaGroup {
        name: "OpenCode Go".to_owned(),
        windows,
    }]
}

fn opencode_go(io: &Io<'_>) -> Result<(Vec<QuotaGroup>, Option<String>), String> {
    let mut keys: Vec<(String, Option<crate::providers::CredentialSource>)> = Vec::new();
    if let Some(credential) = (io.key)("opencode-go")
        .filter(|credential| !credential.value.trim().is_empty())
    {
        keys.push((credential.value, Some(credential.source)));
    }
    for (_, key) in opencode_go_keys(io.home.as_deref()) {
        if !keys.iter().any(|(existing, _)| existing == &key) {
            keys.push((key, None));
        }
    }
    if keys.is_empty() {
        return Err("No OpenCode Go key was found".to_owned());
    }
    // A machine can hold several Go accounts: the first one with a live subscription answers.
    let mut error = "OpenCode Go usage is unavailable".to_owned();
    for (key, source) in keys {
        let headers = [
            ("accept", "application/json".to_owned()),
            ("authorization", format!("Bearer {key}")),
            ("x-opencode-session", "ada-quota".to_owned()),
            ("user-agent", "ADA quota provider".to_owned()),
        ];
        let credential = source.map(|source| crate::providers::ResolvedCredential {
            value: key.clone(),
            source,
        });
        let body = match (io.get)(OPENCODE_GO_USAGE_URL, &headers) {
            Ok((200, body)) => body,
            Ok((401, _)) => {
                if let Some(credential) = &credential {
                    mark_probe(io, "opencode-go", Some(credential), false);
                }
                error = match &credential {
                    Some(credential) => crate::providers::auth_rejection_message(
                        "opencode-go",
                        credential.source,
                        Some(401),
                    ),
                    None => "The OpenCode Go key has expired; create a new one in the Console".to_owned(),
                };
                continue;
            }
            Ok((403, _)) => {
                if let Some(credential) = &credential {
                    mark_probe(io, "opencode-go", Some(credential), false);
                }
                error = match &credential {
                    Some(credential) => crate::providers::auth_rejection_message(
                        "opencode-go",
                        credential.source,
                        Some(403),
                    ),
                    None => "This OpenCode workspace has no Go subscription".to_owned(),
                };
                continue;
            }
            Ok((status, _)) => {
                error = format!("HTTP {status}");
                continue;
            }
            Err(text) => {
                error = text;
                continue;
            }
        };
        let payload: Value = match serde_json::from_str(&body) {
            Ok(payload) => payload,
            Err(_) => continue,
        };
        let groups = parse_opencode_go_usage(&payload);
        if groups.is_empty() {
            continue;
        }
        if let Some(credential) = &credential {
            mark_probe(io, "opencode-go", Some(credential), true);
        }
        return Ok((groups, None));
    }
    Err(error)
}

// ---- Cache and probe --------------------------------------------------------------------------

enum Outcome {
    /// The groups and, when the provider publishes a plan, its name for the label.
    Ready(Vec<QuotaGroup>, Option<String>),
    Failed(String),
}

impl Outcome {
    fn quota(self, provider: &'static str, label: &str, checked_at: i64) -> ProviderQuota {
        match self {
            Outcome::Ready(groups, plan) => ProviderQuota {
                provider: provider.to_owned(),
                label: plan.map_or_else(|| label.to_owned(), |plan| format!("{label} · {plan}")),
                groups,
                checked_at,
                error: None,
            },
            Outcome::Failed(error) => ProviderQuota {
                provider: provider.to_owned(),
                label: label.to_owned(),
                groups: Vec::new(),
                checked_at,
                error: Some(error),
            },
        }
    }
}

fn check(provider: &'static str, io: &Io<'_>) -> Outcome {
    let result = match provider {
        "antigravity" => antigravity(io),
        "claude" => claude(io),
        "codex" => codex(io),
        "cursor" => cursor(io),
        "opencode-go" => opencode_go(io),
        _ => commandcode(io),
    };
    match result {
        Ok((groups, plan)) => Outcome::Ready(groups, plan),
        Err(error) => Outcome::Failed(error),
    }
}

struct Cached {
    at: i64,
    quota: ProviderQuota,
}

/// The per-provider cache and the probe: the panel asks from its own thread, never from the
/// interface.
#[derive(Default)]
pub struct Quotas {
    entries: Mutex<HashMap<&'static str, Cached>>,
}

impl Quotas {
    pub fn new() -> Self {
        Self::default()
    }

    fn cached(&self, provider: &'static str, now: i64) -> Option<ProviderQuota> {
        let entries = self.entries.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let hit = entries.get(provider)?;
        let life = if hit.quota.error.is_some() {
            FAILURE_MS
        } else {
            CACHE_MS
        };
        (now - hit.at < life).then(|| hit.quota.clone())
    }

    fn store(&self, provider: &'static str, quota: &ProviderQuota) {
        let mut entries = self.entries.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        entries.insert(provider, Cached { at: quota.checked_at, quota: quota.clone() });
    }

    fn one(&self, provider: &'static str, label: &'static str, io: &Io<'_>) -> ProviderQuota {
        if let Some(hit) = self.cached(provider, io.now) {
            return hit;
        }
        let quota = check(provider, io).quota(provider, label, io.now);
        self.store(provider, &quota);
        quota
    }

    /// The six providers at once, in the legacy's order: a cached answer is served without
    /// touching anything, and each one fails on its own.
    pub fn collect(&self, io: &Io<'_>) -> Vec<ProviderQuota> {
        std::thread::scope(|scope| {
            let handles: Vec<_> = PROVIDERS
                .iter()
                .map(|entry| {
                    let (provider, label) = *entry;
                    scope.spawn(move || self.one(provider, label, io))
                })
                .collect();
            handles
                .into_iter()
                .filter_map(|handle| handle.join().ok())
                .collect()
        })
    }

    /// The panel command's answer: the table as JSON.
    pub fn probe(&self, io: &Io<'_>) -> Value {
        serde_json::to_value(self.collect(io)).unwrap_or_else(|_| Value::Array(Vec::new()))
    }
}

