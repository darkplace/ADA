//! What Settings → Integrations can honestly say about each integration (`integrations-checks`):
//! one local probe per id, run on demand, never at start-up and never on the UI thread.
//!
//! Command, view to app (a post): `integrations.check` with `{ "id": "searxng" | "context7" |
//! "ida-pro" | "rea" | "zword" }`. The probe runs on its own thread with an 8 s timeout, so the UI thread
//! only spawns it. A check already running for the same id absorbs a second press.
//!
//! Event, app to view: `integrations.status`, one object when a probe ends: the [`Check`] fields
//! below plus the `id` it belongs to. The map of every id's last result also rides each snapshot
//! as `integrations.status`.
//!
//! ```json
//! { "<id>": { "state": "ok" | "failed" | "missing" | "unavailable",
//!             "detail": "...", "code": "timeout", "latencyMs": 12, "checkedAt": 1760000000000 } }
//! ```
//!
//! What each probe does (and does not):
//! * `searxng`: `GET <settings.integrations.research.searxngUrl>`; without a saved URL
//!   the check is `missing`, no network request. No redirects followed. A 2xx is
//!   `ok` with the latency; a refused or timed-out connection or any other status is `failed` with
//!   a code (`timeout`, `unreachable`, `http-<status>`, `invalid-url`).
//! * `context7`: whether the keyring holds the Context7 slot. No network, and the value is never
//!   read into the result. Present is `ok`, absent is `missing`, a keyring that cannot be read is
//!   `failed`.
//! * `ida-pro`: a picker token permits a directory check, returning valid/invalid only.
//!   Free-form paths are not checkable; no configured path is `missing`.
//! * `rea`: checks the local installation directory, the exact `rea-agents@7.2.0` version, CLI
//!   entrypoint and Node executable, and validates `node --version` against the REA 7.2.0 engine
//!   range (`^22.23.4 || ^24.22.1 || >=26.12.1`); a different/missing version, an incompatible
//!   Node or an unrunnable Node fails the check with the observed version/reason instead of
//!   declaring REA ready. Its `mcp-probe` action opens the live MCP server on demand, verifies
//!   server 7.2.0 plus `export_evidence_bundle`/`import_evidence_bundle`, reports the tool count
//!   and closes; it never runs at app start-up or in the specialist sandbox.
//!
//! A setting is read from `integrations.<id>.config.<key>` (where the views store it) or, failing
//! that, `integrations.<id>.<key>`.
use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ada_llm::chat::ToolSpec;
use ada_store::{KEYRING_SERVICE, Keyring, KeyringError, SecretSlot};
use serde_json::{Value, json};

pub mod idapro;
pub mod research;

pub const CHECK: &str = "integrations.check";
pub const ACTION: &str = "integrations.action";
pub const STATUS: &str = "integrations.status";
pub const COMMANDS: [&str; 2] = [CHECK, ACTION];

/// How long one check may run before it is reported as `failed` with `timeout`.
pub const TIMEOUT: Duration = Duration::from_secs(8);

/// The SearXNG address the views show when none is saved (`KNOWN.research` in
/// `BuilderEngines.tsx`), so a check works on an install with no settings.
pub const DEFAULT_SEARXNG_URL: &str = "";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Id {
    Searxng,
    Context7,
    IdaPro,
    Rea,
    Zword,
}

impl Id {
    pub const ALL: [Id; 5] = [
        Self::Searxng,
        Self::Context7,
        Self::IdaPro,
        Self::Rea,
        Self::Zword,
    ];

    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|known| known.as_str() == id)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Searxng => "searxng",
            Self::Context7 => "context7",
            Self::IdaPro => "ida-pro",
            Self::Rea => "rea",
            Self::Zword => "zword",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Ok,
    Failed,
    Missing,
    Unavailable,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Failed => "failed",
            Self::Missing => "missing",
            Self::Unavailable => "unavailable",
        }
    }
}

/// One fix button attached to a failing or missing sub-check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckFix {
    pub action: String,
    pub label: String,
}

/// One sub-check inside an integration's status payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubCheck {
    pub id: String,
    pub label: String,
    pub state: State,
    pub detail: Option<String>,
    pub fix: Option<CheckFix>,
}

impl SubCheck {
    pub fn to_json(&self) -> Value {
        let mut map = serde_json::Map::new();
        map.insert("id".into(), json!(self.id));
        map.insert("label".into(), json!(self.label));
        map.insert("state".into(), json!(self.state.as_str()));
        if let Some(detail) = &self.detail {
            map.insert("detail".into(), json!(detail));
        }
        if let Some(fix) = &self.fix {
            map.insert(
                "fix".into(),
                json!({ "action": fix.action, "label": fix.label }),
            );
        }
        Value::Object(map)
    }
}

/// One actionable button advertised by an integration card (`view.actions`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntegrationAction {
    pub id: String,
    pub label: String,
}

impl IntegrationAction {
    pub fn to_json(&self) -> Value {
        json!({ "id": self.id, "label": self.label })
    }
}

/// The result of one probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub state: State,
    pub detail: Option<String>,
    pub code: Option<String>,
    pub latency_ms: Option<u64>,
    /// Unix milliseconds; `None` for a state that was declared, not checked.
    pub checked_at: Option<i64>,
    /// Optional installed version (used by REA).
    pub version: Option<String>,
    /// Optional granular sub-checks with optional fix actions.
    pub checks: Vec<SubCheck>,
    /// Optional actions the integration card exposes.
    pub actions: Vec<IntegrationAction>,
}

impl Check {
    fn new(state: State, detail: impl Into<String>) -> Self {
        Self {
            state,
            detail: Some(detail.into()),
            code: None,
            latency_ms: None,
            checked_at: None,
            version: None,
            checks: Vec::new(),
            actions: Vec::new(),
        }
    }

    fn with_code(mut self, code: impl Into<String>) -> Self {
        self.code = Some(code.into());
        self
    }

    fn with_latency(mut self, latency: Duration) -> Self {
        self.latency_ms = Some(u64::try_from(latency.as_millis()).unwrap_or(u64::MAX));
        self
    }

    fn with_version(mut self, version: Option<String>) -> Self {
        self.version = version;
        self
    }

    fn with_checks(mut self, checks: Vec<SubCheck>) -> Self {
        self.checks = checks;
        self
    }

    fn with_actions(mut self, actions: Vec<IntegrationAction>) -> Self {
        self.actions = actions;
        self
    }

    fn at(mut self, now_ms: i64) -> Self {
        self.checked_at = Some(now_ms);
        self
    }

    fn timeout(timeout: Duration) -> Self {
        Self::new(
            State::Failed,
            format!("the check did not finish within {} s", timeout.as_secs()),
        )
        .with_code("timeout")
    }

    /// The object the views read (see the module docs). Absent fields are left out, not nulled.
    pub fn to_json(&self) -> Value {
        let mut map = serde_json::Map::new();
        map.insert("state".into(), json!(self.state.as_str()));
        if let Some(detail) = &self.detail {
            map.insert("detail".into(), json!(detail));
        }
        if let Some(code) = &self.code {
            map.insert("code".into(), json!(code));
        }
        if let Some(latency) = self.latency_ms {
            map.insert("latencyMs".into(), json!(latency));
        }
        if let Some(at) = self.checked_at {
            map.insert("checkedAt".into(), json!(at));
        }
        if let Some(version) = &self.version {
            map.insert("version".into(), json!(version));
        }
        if !self.checks.is_empty() {
            map.insert(
                "checks".into(),
                Value::Array(self.checks.iter().map(SubCheck::to_json).collect()),
            );
        }
        if !self.actions.is_empty() {
            map.insert(
                "actions".into(),
                Value::Array(
                    self.actions
                        .iter()
                        .map(IntegrationAction::to_json)
                        .collect(),
                ),
            );
        }
        Value::Object(map)
    }
}


/// The `integrations.status` map of the snapshot.
pub fn status_json(status: &BTreeMap<String, Check>) -> Value {
    Value::Object(
        status
            .iter()
            .map(|(id, check)| (id.clone(), check.to_json()))
            .collect(),
    )
}

/// The `integrations.status` event for one finished check.
pub fn event_json(id: Id, check: &Check) -> Value {
    let mut out = check.to_json();
    if let Some(map) = out.as_object_mut() {
        map.insert("id".into(), json!(id.as_str()));
    }
    out
}

/// The `id` of an `integrations.check` post, if it names a known integration.
pub fn parse_id(data: &Value) -> Option<Id> {
    data.get("id").and_then(Value::as_str).and_then(Id::parse)
}

/// A non-blank string setting of an integration.
pub(crate) fn setting<'a>(settings: &'a Value, id: &str, key: &str) -> Option<&'a str> {
    let entry = &settings["integrations"][id];
    let read = |value: &'a Value| {
        value
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
    };
    read(&entry["config"][key]).or_else(|| read(&entry[key]))
}

// ---- local probes ------------------------------------------------------------------------

/// `GET url`, no redirects. 2xx is `ok`; everything else is `failed` with a code.
pub fn check_searxng(url: &str, timeout: Duration) -> Check {
    if url.trim().is_empty() {
        return Check::new(
            State::Missing,
            "configure a SearXNG URL in Settings → Integrations",
        )
        .with_code("missing-url");
    }
    let shown = redact(url);
    let valid = ureq::http::Uri::try_from(url).is_ok_and(|uri| {
        matches!(uri.scheme_str(), Some("http" | "https")) && uri.authority().is_some()
    });
    if !valid {
        return Check::new(State::Failed, format!("{shown} is not an http(s) URL"))
            .with_code("invalid-url");
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .timeout_global(Some(timeout))
        .build()
        .into();
    let started = Instant::now();
    match agent.get(url).call() {
        Ok(response) => {
            let status = response.status().as_u16();
            let latency = started.elapsed();
            if (200..300).contains(&status) {
                Check::new(State::Ok, format!("{shown} answered HTTP {status}"))
                    .with_latency(latency)
            } else {
                Check::new(State::Failed, format!("{shown} answered HTTP {status}"))
                    .with_code(format!("http-{status}"))
                    .with_latency(latency)
            }
        }
        Err(error) => {
            let timed_out = matches!(error, ureq::Error::Timeout(_))
                || matches!(&error, ureq::Error::Io(io) if io.kind() == std::io::ErrorKind::TimedOut);
            let code = if timed_out { "timeout" } else { "unreachable" };
            Check::new(State::Failed, format!("cannot reach {shown}: {error}")).with_code(code)
        }
    }
}

/// Presence of the Context7 slot. The value is dropped unread.
pub fn check_context7(keyring: &Result<Arc<dyn Keyring>, KeyringError>) -> Check {
    let account = SecretSlot::Context7.account();
    match keyring
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|ring| ring.get(KEYRING_SERVICE, &account))
    {
        Ok(Some(_)) => Check::new(State::Ok, "key present"),
        Ok(None) => Check::new(
            State::Missing,
            "no Context7 key is stored; add it in Settings → Integrations",
        ),
        Err(error) => Check::new(State::Failed, error.to_string()).with_code("keyring"),
    }
}

/// Free-form paths never authorize filesystem metadata queries.
pub fn check_ida(dir: Option<&str>) -> Check {
    let Some(dir) = dir else {
        return Check::new(
            State::Missing,
            "no IDA Pro user directory is configured (Settings → Integrations → IDA Pro)",
        );
    };
    let _ = dir;
    Check::new(
        State::Unavailable,
        "directory cannot be checked without a file-dialog grant",
    )
    .with_code("not-checkable")
}

fn check_ida_selected(dir: Option<&str>, token: Option<&str>) -> Check {
    let Some(token) = token else {
        return check_ida(dir);
    };
    let selected = crate::fs_pick::consume(token, crate::fs_pick::PICK_FILE);
    let Ok(path) = selected else {
        return check_ida(dir);
    };
    if dir.map(std::path::Path::new) != Some(path.as_path()) {
        return check_ida(dir);
    }
    if path.is_dir() {
        Check::new(State::Ok, "selected directory is valid")
    } else {
        Check::new(State::Failed, "selected directory is invalid").with_code("invalid-directory")
    }
}

/// Reads REA's installed version from `node_modules/rea-agents/package.json` or
/// `package.json` (the directory is discovered per OS by [`crate::detection::rea`]).
pub fn rea_version_at(directory: &Path) -> Option<String> {
    crate::detection::rea::version_at(directory)
}

/// Checks the REA installation and Node runtime from the single [`crate::detection::rea::probe`]
/// result, so `snapshot.detection.rea` and `snapshot.integrations.status.rea` never diverge.
pub fn check_rea() -> Check {
    let status = crate::detection::rea::probe();
    check_rea_status(&status)
}

fn rea_actions() -> Vec<IntegrationAction> {
    vec![
        IntegrationAction {
            id: "recheck".into(),
            label: "Recheck".into(),
        },
        IntegrationAction {
            id: "mcp-probe".into(),
            label: "Probe live MCP".into(),
        },
    ]
}

fn rea_recheck_fix() -> Option<CheckFix> {
    Some(CheckFix {
        action: "recheck".into(),
        label: "Recheck".into(),
    })
}

/// Derives the integration [`Check`] from one [`crate::detection::rea::ReaStatus`]. The state,
/// detail, code and sub-checks all come from the same probe result; no second probe or Node
/// execution happens here.
pub fn check_rea_status(status: &crate::detection::rea::ReaStatus) -> Check {
    use crate::detection::rea::{REA_ENTRYPOINT, REA_NODE_RANGE, REA_VERSION, ReaState};

    let actions = rea_actions();
    let expected = REA_VERSION;
    let error = status.error.clone();
    let Some(directory) = status
        .directory
        .as_ref()
        .filter(|directory| directory.is_dir())
    else {
        let detail = error.unwrap_or_else(|| {
            format!("REA {expected} is not installed: not found in the usual locations")
        });
        return Check::new(State::Unavailable, detail)
            .with_code("rea-directory-missing")
            .with_checks(vec![SubCheck {
                id: "rea-dir".into(),
                label: "REA directory".into(),
                state: State::Missing,
                detail: Some(format!("REA {expected} not installed")),
                fix: rea_recheck_fix(),
            }])
            .with_actions(actions);
    };
    let version = status.version.clone();
    let version_ok = version.as_deref() == Some(expected);
    let version_detail = match version.as_deref() {
        Some(observed) if observed == expected => format!("v{observed}"),
        Some(observed) => format!("REA version {observed} does not match {expected}"),
        None => format!("REA {expected} installation required (version not declared)"),
    };
    let has_entry = directory.join(REA_ENTRYPOINT).is_file();
    let node_missing_detail = "node missing".to_owned();
    let (node_state, node_detail) = match status.node.as_ref() {
        None => (State::Missing, Some(node_missing_detail)),
        Some(path) => {
            let path_text = path.display().to_string();
            if status.state == ReaState::Ok {
                (State::Ok, Some(path_text))
            } else if !has_entry || !version_ok {
                // The probe stops at the earlier failure, so Node exists but was not versioned.
                (State::Ok, Some(path_text))
            } else {
                let detail = error
                    .clone()
                    .unwrap_or_else(|| "Node.js is incompatible".to_owned());
                (State::Failed, Some(detail))
            }
        }
    };
    let checks = vec![
        SubCheck {
            id: "rea-dir".into(),
            label: "REA directory".into(),
            state: State::Ok,
            detail: Some(directory.display().to_string()),
            fix: None,
        },
        SubCheck {
            id: "rea-entry".into(),
            label: "REA entrypoint".into(),
            state: if has_entry { State::Ok } else { State::Missing },
            detail: Some(if has_entry {
                directory.join(REA_ENTRYPOINT).display().to_string()
            } else {
                format!("{REA_ENTRYPOINT} missing at {}", directory.display())
            }),
            fix: (!has_entry).then(rea_recheck_fix).flatten(),
        },
        SubCheck {
            id: "rea-version".into(),
            label: "REA version".into(),
            state: if version_ok { State::Ok } else { State::Failed },
            detail: Some(version_detail.clone()),
            fix: (!version_ok).then(rea_recheck_fix).flatten(),
        },
        SubCheck {
            id: "node".into(),
            label: "Node.js runtime".into(),
            state: node_state,
            detail: node_detail,
            fix: (node_state != State::Ok).then(rea_recheck_fix).flatten(),
        },
    ];
    if status.state == ReaState::Ok {
        let version_text = version.clone().unwrap_or_else(|| expected.to_owned());
        let node_text = status
            .node
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "node".to_owned());
        return Check {
            state: State::Ok,
            detail: Some(format!(
                "REA {version_text} ready at {} · Node.js {node_text}",
                directory.display()
            )),
            code: None,
            latency_ms: None,
            checked_at: None,
            version,
            checks,
            actions,
        };
    }
    if !has_entry {
        return Check::new(
            State::Unavailable,
            error.unwrap_or_else(|| {
                format!(
                    "REA entrypoint missing ({REA_ENTRYPOINT}) at {}",
                    directory.display()
                )
            }),
        )
        .with_code("rea-entrypoint-missing")
        .with_version(version)
        .with_checks(checks)
        .with_actions(actions);
    }
    if !version_ok {
        let code = if version.is_some() {
            "rea-version-mismatch"
        } else {
            "rea-version"
        };
        return Check::new(State::Failed, version_detail)
            .with_code(code)
            .with_version(version)
            .with_checks(checks)
            .with_actions(actions);
    }
    if status.node.is_none() {
        return Check::new(
            State::Unavailable,
            error.unwrap_or_else(|| "Node.js executable not found (node)".to_owned()),
        )
        .with_code("rea-node-missing")
        .with_version(version)
        .with_checks(checks)
        .with_actions(actions);
    }
    let detail = error.unwrap_or_else(|| {
        format!("Node.js does not satisfy REA {expected} engine range {REA_NODE_RANGE}")
    });
    Check::new(State::Failed, detail)
        .with_code("rea-node-version")
        .with_version(version)
        .with_checks(checks)
        .with_actions(actions)
}

/// Opens the live REA MCP server on demand (host only, never start-up or sandbox), verifies it is
/// REA 7.2.0 with both evidence bundle tools, and closes it.
fn probe_live_mcp(timeout: Duration) -> Result<crate::rea_mcp::ReaMcpProbe, String> {
    let rea_dir = crate::detection::rea::directory().ok_or_else(|| {
        "REA 7.2.0 installation not found (detection requires rea-agents 7.2.0)".to_owned()
    })?;
    let node = crate::detection::rea::node()
        .ok_or_else(|| "Node.js executable not found (node)".to_owned())?;
    let connection = crate::rea_mcp::ReaMcpConnection::spawn(&rea_dir, &node, timeout)
        .map_err(|error| error.to_string())?;
    let result = connection
        .probe_7_2_0()
        .map_err(|error| error.to_string());
    drop(connection);
    result
}

fn zword_actions() -> Vec<IntegrationAction> {
    vec![
        IntegrationAction {
            id: "recheck".into(),
            label: "Recheck".into(),
        },
        IntegrationAction {
            id: "mcp-probe".into(),
            label: "Probe live MCP".into(),
        },
    ]
}

/// Derives the zword integration state from the shared tooling availability detection.
pub fn check_zword_status(status: &crate::tooling::ZwordAvailability) -> Check {
    let actions = zword_actions();
    if status.verified && status.installed {
        let path = status
            .path
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "zword".to_owned());
        return Check::new(
            State::Ok,
            format!("zword {} ready at {path}", crate::tooling::ZWORD_VERSION),
        )
        .with_version(status.version.clone())
        .with_actions(actions);
    }
    let code = format!("zword-{}", status.state);
    let state = match status.state {
        "missing" => State::Missing,
        "version-mismatch" => State::Failed,
        _ => State::Unavailable,
    };
    Check::new(state, status.detail.clone())
        .with_code(code)
        .with_version(status.version.clone())
        .with_actions(actions)
}

/// Checks the zword installation from the single shared tooling availability probe.
pub fn check_zword() -> Check {
    check_zword_status(&crate::tooling::zword_availability())
}

/// Opens the live zword MCP server on demand with a private temporary store/state and an empty
/// bounded import root, verifies zword-mcp 0.2.6 with the compact catalog, and closes/cleans it.
fn probe_live_zword_mcp(timeout: Duration) -> Result<crate::zword_mcp::ZwordMcpProbe, String> {
    let deadline = Instant::now() + timeout;
    let availability = crate::tooling::zword_availability();
    if !availability.verified || !availability.installed {
        return Err(format!(
            "zword-mcp {} is not available: {}",
            crate::tooling::ZWORD_VERSION,
            availability.detail
        ));
    }
    let binary = availability
        .zword_mcp_path
        .ok_or_else(|| "detected zword-mcp executable path is unavailable".to_owned())?;
    let data_dir = ada_store::data_dir_from_env().map_err(|error| {
        format!("cannot resolve ADA data directory for the zword MCP probe: {error}")
    })?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| i64::try_from(duration.as_nanos()).ok())
        .unwrap_or(0);
    let root = data_dir
        .join("tools")
        .join("zword")
        .join(format!("mcp-probe-{}-{stamp}", std::process::id()));
    let setup = (|| -> Result<(), String> {
        crate::platform::fs::create_dir_all_private(&root).map_err(|error| {
            format!("cannot create private zword MCP probe folder {}: {error}", root.display())
        })?;
        for name in ["store", "state", "samples"] {
            crate::platform::fs::create_dir_private(&root.join(name)).map_err(|error| {
                format!(
                    "cannot create private zword MCP probe folder {}: {error}",
                    root.join(name).display()
                )
            })?;
        }
        Ok(())
    })();
    if let Err(error) = setup {
        let _ = std::fs::remove_dir_all(&root);
        return Err(error);
    }
    let launch = crate::zword_mcp::ZwordMcpLaunch {
        binary,
        store: root.join("store"),
        import_root: root.join("samples"),
        state_dir: root.join("state"),
        strict_path_trust: cfg!(target_os = "windows"),
        cleanup_root: Some(root.clone()),
    };
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        let _ = std::fs::remove_dir_all(&root);
        return Err(format!(
            "zword MCP probe exceeded its total deadline of {} ms before starting",
            timeout.as_millis()
        ));
    }
    let connection = match crate::zword_mcp::ZwordMcpConnection::spawn(launch, remaining) {
        Ok(connection) => connection,
        Err(error) => {
            let _ = std::fs::remove_dir_all(&root);
            return Err(error.to_string());
        }
    };
    let result = connection
        .probe_0_2_6()
        .map_err(|error| error.to_string());
    drop(connection);
    result
}

/// The URL as it may be shown: a `user:password@` part becomes `***@`.
fn redact(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    match rest[..authority_end].rfind('@') {
        Some(at) => format!("{scheme}://***@{}", &rest[at + 1..]),
        None => url.to_owned(),
    }
}

/// The saved SearXNG URL, or the default when it is unset or blank.
fn searxng_url(settings: &Value) -> String {
    setting(settings, "research", "searxngUrl")
        .unwrap_or(DEFAULT_SEARXNG_URL)
        .to_owned()
}

// ---- running a check on a worker thread ---------------------------------------------------

/// What a check reads from the app. Taken on the UI thread, so the worker never touches the
/// store or the shell's data.
pub struct Inputs {
    pub ida_token: Option<String>,
    pub settings: Value,
    pub keyring: Result<Arc<dyn Keyring>, KeyringError>,
}

/// Runs one probe to completion; blocks for as long as it takes.
fn run_probe(id: Id, inputs: &Inputs, timeout: Duration) -> Check {
    match id {
        Id::Searxng => {
            let url = searxng_url(&inputs.settings);
            let mut check = check_searxng(&url, timeout);
            let fix = (check.state != State::Ok).then(|| CheckFix {
                action: "recheck".into(),
                label: "Recheck".into(),
            });
            check.checks = vec![SubCheck {
                id: "searxng".into(),
                label: "SearXNG JSON API".into(),
                state: check.state,
                detail: check.detail.clone(),
                fix,
            }];
            check.actions = vec![IntegrationAction {
                id: "recheck".into(),
                label: "Recheck".into(),
            }];
            check
        }
        Id::Context7 => {
            let mut check = check_context7(&inputs.keyring);
            check.checks = vec![SubCheck {
                id: "context7".into(),
                label: "Context7 API key".into(),
                state: check.state,
                detail: check.detail.clone(),
                fix: (check.state != State::Ok).then(|| CheckFix {
                    action: "recheck".into(),
                    label: "Recheck".into(),
                }),
            }];
            check.actions = vec![IntegrationAction {
                id: "recheck".into(),
                label: "Recheck".into(),
            }];
            check
        }
        Id::IdaPro => {
            let mut check = check_ida_selected(
                setting(&inputs.settings, "ida-pro", "userDir"),
                inputs.ida_token.as_deref(),
            );
            let mut subchecks = vec![SubCheck {
                id: "user-dir".into(),
                label: "IDA Pro directory".into(),
                state: check.state,
                detail: check.detail.clone(),
                fix: None,
            }];
            let ping = idapro::ping(&inputs.settings);
            match ping {
                Ok(pong) => {
                    let ver = pong
                        .get("version")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown");
                    let ok = ver == idapro::PLUGIN_VERSION;
                    subchecks.push(SubCheck {
                        id: "plugin-answers".into(),
                        label: "IDA Pro plugin".into(),
                        state: if ok { State::Ok } else { State::Failed },
                        detail: Some(format!("Plugin {ver}")),
                        fix: (!ok).then(|| CheckFix {
                            action: "recheck".into(),
                            label: "Recheck".into(),
                        }),
                    });
                    if ok && check.state == State::Unavailable {
                        check.state = State::Ok;
                        check.code = None;
                        check.detail = Some(format!("Plugin {ver} answered"));
                    }
                }
                Err(err) => {
                    // On Windows the bridge needs a plugin/adapter listening on the derived named
                    // pipe; report that honest failed subcheck and degrade an otherwise Ok root.
                    #[cfg(target_os = "windows")]
                    {
                        if check.state == State::Ok {
                            check.state = State::Failed;
                            check.code = None;
                            check.detail = Some(err.message.clone());
                        }
                        subchecks.push(SubCheck {
                            id: "plugin-answers".into(),
                            label: "IDA Pro plugin".into(),
                            state: State::Failed,
                            detail: Some(err.message),
                            fix: Some(CheckFix {
                                action: "recheck".into(),
                                label: "Recheck".into(),
                            }),
                        });
                    }
                    #[cfg(not(target_os = "windows"))]
                    {
                        let _ = err;
                    }
                }
            }
            check.checks = subchecks;
            check.actions = vec![IntegrationAction {
                id: "recheck".into(),
                label: "Recheck".into(),
            }];
            check
        }
        Id::Rea => check_rea(),
        Id::Zword => check_zword(),
    }
}

/// Request parsed from an `integrations.action` post `{ requestId?, id, action }`.
#[derive(Debug, Clone)]
pub struct ActionRequest {
    pub request_id: Option<String>,
    pub id: String,
    pub action: String,
}

impl ActionRequest {
    pub fn parse(data: &Value) -> Result<Self, String> {
        let id = data
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "integrations.action requires `id`".to_owned())?
            .to_owned();
        let action = data
            .get("action")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "integrations.action requires `action`".to_owned())?
            .to_owned();
        let request_id = data
            .get("requestId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        Ok(Self {
            request_id,
            id,
            action,
        })
    }
}

/// Result emitted as the `integrations.action` event `{ requestId?, id, action, ok, detail?, error? }`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionReply {
    pub request_id: Option<String>,
    pub id: String,
    pub action: String,
    pub ok: bool,
    pub detail: Option<String>,
    pub error: Option<String>,
    pub refreshed: Option<(Id, Check)>,
}

impl ActionReply {
    pub fn to_json(&self) -> Value {
        let mut map = serde_json::Map::new();
        map.insert("id".into(), json!(self.id));
        map.insert("action".into(), json!(self.action));
        map.insert("ok".into(), json!(self.ok));
        if let Some(req) = &self.request_id {
            map.insert("requestId".into(), json!(req));
        }
        if let Some(detail) = &self.detail {
            map.insert("detail".into(), json!(detail));
        }
        if let Some(error) = &self.error {
            map.insert("error".into(), json!(error));
        }
        Value::Object(map)
    }
}

fn status_id_for_action(id: &str) -> Option<Id> {
    match id {
        "research" => Some(Id::Searxng),
        other => Id::parse(other),
    }
}

/// Executes one `integrations.action` request synchronously (must be called on a worker thread).
pub fn execute_action(req: ActionRequest, inputs: &Inputs, timeout: Duration) -> ActionReply {
    let mut probe = |timeout: Duration| probe_live_mcp(timeout);
    let mut zword_probe = |timeout: Duration| probe_live_zword_mcp(timeout);
    execute_action_with_probes(req, inputs, timeout, &mut probe, &mut zword_probe)
}

/// Guidance for the `install-plugin` action. On Windows it names the derived named pipe the
/// plugin or adapter must listen on; Unix keeps the original message.
#[cfg(target_os = "windows")]
fn ida_install_plugin_detail(settings: &Value) -> String {
    let pipe = idapro::user_dir(settings)
        .map(|dir| idapro::socket_path(&dir).display().to_string())
        .unwrap_or_else(|| r"\\.\pipe\ada-ida-<16hex>".to_owned());
    format!(
        "Copy rea_harness_ida_plugin.py into your IDA Pro plugins folder and reopen the database. On Windows the plugin or adapter must listen on the named pipe {pipe} with rea-harness-ida-1."
    )
}

#[cfg(not(target_os = "windows"))]
fn ida_install_plugin_detail(_settings: &Value) -> String {
    "Copy rea_harness_ida_plugin.py into your IDA Pro plugins folder and reopen the database."
        .into()
}

#[allow(dead_code)]
fn execute_action_with_probe(
    req: ActionRequest,
    inputs: &Inputs,
    timeout: Duration,
    probe_mcp: &mut dyn FnMut(Duration) -> Result<crate::rea_mcp::ReaMcpProbe, String>,
) -> ActionReply {
    let mut zword_probe = |timeout: Duration| probe_live_zword_mcp(timeout);
    execute_action_with_probes(req, inputs, timeout, probe_mcp, &mut zword_probe)
}

#[allow(dead_code)]
fn execute_action_with_zword_probe(
    req: ActionRequest,
    inputs: &Inputs,
    timeout: Duration,
    probe_zword: &mut dyn FnMut(Duration) -> Result<crate::zword_mcp::ZwordMcpProbe, String>,
) -> ActionReply {
    let mut probe_mcp = |timeout: Duration| probe_live_mcp(timeout);
    execute_action_with_probes(req, inputs, timeout, &mut probe_mcp, probe_zword)
}

fn execute_action_with_probes(
    req: ActionRequest,
    inputs: &Inputs,
    timeout: Duration,
    probe_mcp: &mut dyn FnMut(Duration) -> Result<crate::rea_mcp::ReaMcpProbe, String>,
    probe_zword: &mut dyn FnMut(Duration) -> Result<crate::zword_mcp::ZwordMcpProbe, String>,
) -> ActionReply {
    let target_id = status_id_for_action(&req.id);
    let Some(check_id) = target_id else {
        return ActionReply {
            request_id: req.request_id,
            id: req.id,
            action: req.action,
            ok: false,
            detail: None,
            error: Some("Unknown integration id".into()),
            refreshed: None,
        };
    };
    let (ok, detail, error) = match (check_id, req.action.as_str()) {
        (_, "recheck") => (true, Some("Status refreshed".into()), None),
        (Id::Rea, "mcp-probe") => match probe_mcp(timeout) {
            Ok(probed) => (
                true,
                Some(format!(
                    "REA MCP {} ready · {} tools (export_evidence_bundle, import_evidence_bundle available)",
                    probed.version, probed.tools
                )),
                None,
            ),
            Err(error) => (false, None, Some(error)),
        },
        (Id::Zword, "mcp-probe") => match probe_zword(timeout) {
            Ok(probed) => (
                true,
                Some(format!(
                    "zword-mcp {} ready · {} compact tools",
                    probed.version, probed.tools
                )),
                None,
            ),
            Err(error) => (false, None, Some(error)),
        },
        (Id::IdaPro, "ping") => match idapro::ping(&inputs.settings) {
            Ok(pong) => (
                true,
                Some(format!(
                    "IDA Pro plugin answered ({})",
                    pong.get("version").and_then(Value::as_str).unwrap_or("ok")
                )),
                None,
            ),
            Err(err) => (false, None, Some(err.message)),
        },
        (Id::IdaPro, "install-plugin") => (
            false,
            None,
            Some(ida_install_plugin_detail(&inputs.settings)),
        ),
        (Id::Searxng, "install-searxng" | "update-searxng" | "install" | "update") => (
            false,
            None,
            Some("Configure your SearXNG instance URL in Settings → Integrations.".into()),
        ),
        _ => (
            false,
            None,
            Some(format!("Unknown action `{}` for `{}`", req.action, req.id)),
        ),
    };
    let refreshed = Some((check_id, supervise(check_id, Inputs {
        ida_token: inputs.ida_token.clone(),
        settings: inputs.settings.clone(),
        keyring: inputs.keyring.clone(),
    }, timeout)));
    ActionReply {
        request_id: req.request_id,
        id: req.id,
        action: req.action,
        ok,
        detail,
        error,
        refreshed,
    }
}

/// Delivers an `integrations.action` reply from a worker thread back to the shell.
pub type DeliverAction = Arc<dyn Fn(ActionReply) + Send + Sync>;

/// Spawns `integrations.action` on its own thread so the UI thread never blocks.
pub fn spawn_action(req: ActionRequest, inputs: Inputs, deliver: DeliverAction) -> bool {
    std::thread::Builder::new()
        .name(format!("integration-action-{}", req.id))
        .spawn(move || {
            let reply = execute_action(req, &inputs, TIMEOUT);
            deliver(reply);
        })
        .is_ok()
}

/// All integration tools active for a chat turn (Research + IDA Pro).
pub fn turn_tools(settings: &Value) -> Vec<ToolSpec> {
    let mut specs = research::turn_tools(settings);
    specs.extend(idapro::turn_tools(settings));
    specs
}

/// Dispatches an integration tool call if `name` belongs to Research or IDA Pro.
/// Returns `None` if `name` is not an integration tool.
pub fn invoke_tool(
    settings: &Value,
    keyring: &dyn Keyring,
    name: &str,
    arguments: &str,
) -> Option<Result<Value, String>> {
    if research::is_research_tool(name) {
        return Some(research::invoke(settings, keyring, name, arguments));
    }
    if idapro::short_name(name).is_some() {
        return Some(idapro::invoke(settings, name, arguments));
    }
    None
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

/// Delivers a finished check to the shell. Called from a worker thread, so it must not block.
pub type Deliver = Arc<dyn Fn(Id, Check) + Send + Sync>;

/// The checks in flight: a press while the same id is running is dropped, so presses never queue
/// probes up.
#[derive(Clone, Default)]
pub struct Checker {
    running: Arc<Mutex<HashSet<Id>>>,
}

impl Checker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_running(&self, id: Id) -> bool {
        self.running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&id)
    }

    /// Starts the check of `id` on its own thread and answers through `deliver` when it ends, at
    /// the latest after [`TIMEOUT`]. Returns false (and does nothing) when that id is already
    /// running or the thread cannot start.
    pub fn start(&self, id: Id, inputs: Inputs, deliver: Deliver) -> bool {
        self.start_with(id, inputs, TIMEOUT, deliver)
    }

    pub fn start_with(&self, id: Id, inputs: Inputs, timeout: Duration, deliver: Deliver) -> bool {
        if !self
            .running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id)
        {
            return false;
        }
        let running = self.running.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("integration-check-{}", id.as_str()))
            .spawn(move || {
                let check = supervise(id, inputs, timeout);
                running
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&id);
                deliver(id, check);
            });
        if spawned.is_err() {
            self.running
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&id);
        }
        spawned.is_ok()
    }
}

/// Runs the probe on an inner thread and waits for it at most `timeout`. A probe that hangs (a
/// locked keyring, a stuck mount) is reported as `timeout` and left to finish on its own; it
/// holds nothing the app needs.
fn supervise(id: Id, inputs: Inputs, timeout: Duration) -> Check {
    let (tx, rx) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name(format!("integration-probe-{}", id.as_str()))
        .spawn(move || {
            let _ = tx.send(run_probe(id, &inputs, timeout));
        });
    let check = match spawned {
        Err(error) => {
            Check::new(State::Failed, format!("cannot start the check: {error}")).with_code("spawn")
        }
        Ok(_) => match rx.recv_timeout(timeout) {
            Ok(check) => check,
            Err(mpsc::RecvTimeoutError::Timeout) => Check::timeout(timeout),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                Check::new(State::Failed, "the check stopped unexpectedly").with_code("panic")
            }
        },
    };
    check.at(now_ms())
}

