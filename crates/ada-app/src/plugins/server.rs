//! The plugin settings server (phase P7a): the local HTTP server a plugin exposes so its own
//! settings page can be shown, ported from `src/main/plugins/manager.ts:159-233` and
//! `src/main/core.ts:644-649`.
//!
//! One process per plugin, started on demand and kept until it is stopped:
//!
//! ```text
//! <dataDir>/plugins/<id>/                       cwd, the installed folder
//! <dataDir>/plugins/<id>/data/                  HOME, ADA_PLUGIN_DATA, and server.json
//! <dataDir>/plugins/<id>/data/server.json       the plugin writes { "port": <n> } when it listens
//! ```
//!
//! The process starts in its own session/process group with `env_clear()`, exactly like the MCP
//! supervisor ([`super::runtime`]): Linux runs it through the resolved `setsid` utility, other
//! Unix systems use `process_group(0)`, and Windows stops the tree with `taskkill /T`. So
//! [`stop`](Servers::stop) can signal every group of that session and no child of the server
//! outlives it. The environment is the supervisor's allowlist
//! ([`plugin_env`](super::runtime::plugin_env)) plus three variables:
//!
//! ```text
//! PORT                  the `port` setting, or 0 so the plugin picks one
//! ADA_PLUGIN_TOKEN      TOKEN_BYTES random bytes, hex; the host never logs it
//! HFR_TOKEN             the legacy alias of ADA_PLUGIN_TOKEN
//! ```
//!
//! Nothing else of the host travels: `HOME` and `TMPDIR` point into the private `data/`, and a
//! `capabilities.env` variable or a secret cannot replace `PORT` or the token (they are inserted
//! after [`plugin_env`](super::runtime::plugin_env) built the map). Secret settings reach the
//! process under the same `secrets` grant the MCP supervisor honours; the legacy settings server
//! received no secret values, and this module keeps one environment contract for every plugin
//! process instead of inventing a second one.
//!
//! ## Waiting for `server.json`
//!
//! After the spawn the module polls `data/server.json` every [`POLL`] until [`START_TIMEOUT`]:
//! every iteration checks first whether the process exited (a typed
//! [`ServerError::Exited`]), then reads the file. The file is resolved by canonicalising it and
//! requiring the result to stay inside the canonical `data/`: a symlink planted there cannot make
//! the host read `/etc/…`, and the port must be an integer in `1..=65535`. A stale file is removed
//! before the spawn, so a crashed previous run cannot hand back an old port (the legacy read
//! whatever was there; the removal is the one deviation this module makes on purpose).
//!
//! On success the URL is `http://127.0.0.1:<port>/?token=<token>`. The token authenticates the
//! browser panel against the plugin; it is never printed, never put in a log line and never
//! returned on its own — only inside the URL the UI opens. The process binds `127.0.0.1` because
//! that is the plugin's own choice (it receives the token, not the interface).
//!
//! `root`: as the legacy, the URL gets `&root=<folder>` when the caller names a project folder and
//! the plugin's `scope` setting is not `all`.
//!
//! ## Posts
//!
//! ```text
//! plugins.server.start  { id, root? }  -> { id, running: true, pid, port, url }
//! plugins.server.stop   { id }         -> { id, stopped }
//! plugins.server.status { id }         -> { id, running, pid?, port?, url? }
//! ```
//!
//! All three are answered with the `plugins.reply` host event, keyed by `rid`, the same envelope
//! the Plugins page uses: `{ rid, op, ok, result | error }` with `op` = `server.start`,
//! `server.stop` or `server.status`. None changes the store.
//!
//! Blocking: a start waits up to [`START_TIMEOUT`] and a stop up to [`STOP_GRACE`]. [`handle`] runs
//! every post on its own thread; the shell never calls one from the event thread.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use ada_domain::{Plugin, PluginId, PluginSettingType};
use ada_store::Keyring;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::config::PluginConfig;
use super::runtime::{
    ConfigSource, Host, MemoryConfig, StoreConfig, plugin_env, resolve_command,
};
use super::store::{PluginStore, PluginStoreError};
use crate::terminal::{kill_session, terminate_session};

/// `plugins.server.start`.
pub const START: &str = "plugins.server.start";
/// `plugins.server.stop`.
pub const STOP: &str = "plugins.server.stop";
/// `plugins.server.status`.
pub const STATUS: &str = "plugins.server.status";
/// The one host event every post is answered with (shared with the Plugins page).
pub const REPLY: &str = "plugins.reply";
/// Every post, for the registration in the NSH host.
pub const COMMANDS: [&str; 3] = [START, STOP, STATUS];

/// How long a start waits for `data/server.json` (legacy 10 s).
pub const START_TIMEOUT: Duration = Duration::from_secs(10);
/// After `SIGTERM`, the process gets this long before the rest of its session is killed.
pub const STOP_GRACE: Duration = Duration::from_secs(2);
/// How often `server.json` and the child are checked (legacy 80 ms).
pub const POLL: Duration = Duration::from_millis(80);
/// Random bytes of the token (legacy `randomBytes(16)`).
pub const TOKEN_BYTES: usize = 16;
/// The file the plugin writes once it listens, inside its `data/`.
pub const SERVER_FILE: &str = "server.json";
/// A longer `server.json` is not the plugin's port file.
pub const MAX_SERVER_FILE: u64 = 64 * 1024;
/// A `root` longer than this is refused before it reaches a URL.
pub const MAX_ROOT_CHARS: usize = 4_000;

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Failures of the settings server. Every one names the plugin or the value at fault; none
/// panics on a bad post.
#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    #[error("plugin {id} is not installed")]
    NotInstalled { id: String },
    #[error("plugin {name} is disabled")]
    Disabled { name: String },
    #[error("plugin {name} declares no settings server")]
    NoServer { name: String },
    #[error("server command {command} is not an executable file in the plugin folder or its PATH")]
    CommandNotFound { command: String },
    #[error("cannot start {command}: {source}")]
    Spawn {
        command: String,
        #[source]
        source: std::io::Error,
    },
    #[error("the port setting {value} is not a port between 1 and 65535")]
    InvalidPort { value: String },
    #[error("the server of {name} exited before it reported a port ({code})")]
    Exited { name: String, code: String },
    #[error("the server of {name} did not write data/server.json within the start timeout")]
    Timeout { name: String },
    #[error("data/server.json resolves outside the plugin's data folder")]
    Uncontained,
    #[error("data/server.json is not a regular file")]
    NotAFile,
    #[error("data/server.json is larger than {MAX_SERVER_FILE} bytes")]
    ServerFileTooLarge,
    #[error("plugin {id} was stopped while its server was starting")]
    Stopped { id: String },
    #[error("malformed request: {0}")]
    Malformed(String),
    #[error(transparent)]
    Store(#[from] PluginStoreError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// What a post reports about one plugin's server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub id: String,
    pub running: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// `http://127.0.0.1:<port>/?token=<token>`; `None` when nothing is running.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

impl Status {
    fn idle(id: &PluginId) -> Self {
        Self {
            id: id.as_str().to_owned(),
            running: false,
            pid: None,
            port: None,
            url: None,
        }
    }
}

/// A live settings server.
struct Running {
    pid: u32,
    port: u16,
    url: String,
    child: Mutex<Option<Child>>,
}

impl Running {
    fn alive(&self) -> bool {
        !has_exited(self.pid)
    }

    /// SIGTERM to the session, SIGKILL to whatever is left after [`STOP_GRACE`], then reaps. Safe
    /// to call twice and from any thread: whoever takes the child handle does the work.
    fn stop(&self) {
        let Some(mut child) = locked(&self.child).take() else {
            return;
        };
        terminate_session(self.pid);
        let until = Instant::now() + STOP_GRACE;
        while !has_exited(self.pid) && Instant::now() < until {
            thread::sleep(POLL);
        }
        kill_session(self.pid);
        let _ = child.wait();
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop();
    }
}

impl std::fmt::Debug for Running {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Running")
            .field("pid", &self.pid)
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

/// One plugin's slot: the live process and the pid between spawn and `server.json`.
#[derive(Debug, Default)]
struct Slot {
    /// Held for the whole start. `None` when no server is running.
    state: Mutex<Option<Arc<Running>>>,
    /// The pid between its spawn and the end of the wait, so a stop can signal it without waiting
    /// for `state`.
    starting: Mutex<Option<u32>>,
    /// A stop arrived: a start that was in flight must not keep its process.
    stopped: AtomicBool,
}

struct Inner {
    data_dir: PathBuf,
    slots: Mutex<HashMap<PluginId, Arc<Slot>>>,
}

impl Inner {
    fn slot(&self, id: &PluginId) -> Arc<Slot> {
        locked(&self.slots)
            .entry(id.clone())
            .or_insert_with(|| Arc::new(Slot::default()))
            .clone()
    }

    fn slot_of(&self, id: &PluginId) -> Option<Arc<Slot>> {
        locked(&self.slots).get(id).cloned()
    }
}

impl Drop for Inner {
    /// The app closing is the last owner letting go: no settings server outlives it.
    fn drop(&mut self) {
        let slots: Vec<(PluginId, Arc<Slot>)> = locked(&self.slots)
            .iter()
            .map(|(id, slot)| (id.clone(), slot.clone()))
            .collect();
        for (id, slot) in slots {
            stop_slot(&self.data_dir, &id, &slot);
        }
    }
}

/// Every settings server of the app. Cheap to clone (a clone shares the slots and the language);
/// the last clone dropped stops all of them.
#[derive(Clone)]
pub struct Servers {
    inner: Arc<Inner>,
    /// The host values a start may copy.
    host: Host,
    /// `ADA_PLUGIN_LANGUAGE` for the next start, shared by every clone.
    language: Arc<Mutex<String>>,
    /// How long a start waits for `server.json`. [`START_TIMEOUT`] unless a test lowers it.
    timeout: Duration,
}

impl Servers {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        let data_dir = data_dir.into();
        Self {
            inner: Arc::new(Inner {
                data_dir,
                slots: Mutex::default(),
            }),
            host: Host::current(),
            language: Arc::new(Mutex::new("en".to_owned())),
            timeout: START_TIMEOUT,
        }
    }

    pub fn with_host(mut self, host: Host) -> Self {
        self.host = host;
        self
    }

    pub fn with_language(mut self, language: impl Into<String>) -> Self {
        self.language = Arc::new(Mutex::new(language.into()));
        self
    }

    /// A test seam: a shorter wait than [`START_TIMEOUT`]. It changes nothing else.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// `ADA_PLUGIN_LANGUAGE` for the next start; every clone sees it.
    pub fn set_language(&self, language: impl Into<String>) {
        *locked(&self.language) = language.into();
    }

    /// Starts the plugin's settings server (or reuses the live one) and returns its URL. Blocks:
    /// spawn plus up to [`START_TIMEOUT`] waiting for `data/server.json`. The store, the
    /// configuration and the keyring are read here so the caller passes exactly what the plugin
    /// is allowed to see.
    pub fn start(
        &self,
        store: &PluginStore,
        config: &dyn ConfigSource,
        keyring: Option<&dyn Keyring>,
        id: &PluginId,
    ) -> Result<Status, ServerError> {
        let slot = self.inner.slot(id);
        let mut state = locked(&slot.state);
        if let Some(running) = state.as_ref().filter(|running| running.alive()) {
            return Ok(status_of(id, Some(running.as_ref())));
        }
        if let Some(dead) = state.take() {
            dead.stop();
        }
        slot.stopped.store(false, Ordering::SeqCst);
        let installed = store.get(id)?.ok_or_else(|| ServerError::NotInstalled {
            id: id.as_str().to_owned(),
        })?;
        let name = installed.manifest.name.clone();
        if !installed.enabled {
            return Err(ServerError::Disabled { name });
        }
        let server = installed
            .manifest
            .server
            .as_ref()
            .ok_or_else(|| ServerError::NoServer { name: name.clone() })?;
        let data = store.data_dir(id);
        ensure_private(&data)?;
        ensure_private(&data.join("tmp"))?;
        let settings = config.config(id);
        let port = port_setting(&installed.manifest, &settings)?;
        let secrets = read_secrets(keyring, &installed.manifest, id, &settings);
        let token = token_hex()?;
        let language = locked(&self.language).clone();
        let env = server_env(
            &installed.manifest,
            &data,
            &self.host,
            &language,
            &settings,
            &secrets,
            port,
            &token,
        );
        let executable = resolve_command(
            &server.command,
            &installed.dir,
            self.host.path.as_deref(),
        )
        .ok_or_else(|| ServerError::CommandNotFound {
            command: server.command.clone(),
        })?;
        // A stale file would be read as this run's port before the plugin writes its own.
        let _ = fs::remove_file(data.join(SERVER_FILE));
        let Some(invocation) =
            super::command::plan_for_current(&executable, &server.args)
        else {
            return Err(ServerError::Spawn {
                command: executable.display().to_string(),
                source: std::io::Error::other(format!(
                    "no interpreter is available to run {}",
                    executable.display()
                )),
            });
        };
        let mut command = crate::platform::process::new_session_command_with_raw(
            &invocation.program,
            &invocation.args,
            &installed.dir,
            invocation.raw_command.as_deref(),
        )
        .map_err(|message| ServerError::Spawn {
            command: executable.display().to_string(),
            source: std::io::Error::other(message),
        })?;
        command
            // Nothing of the host travels: only what `server_env` put in.
            .env_clear()
            .envs(env.iter())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = command.spawn().map_err(|source| ServerError::Spawn {
            command: executable.display().to_string(),
            source,
        })?;
        let pid = child.id();
        *locked(&slot.starting) = Some(pid);
        let outcome = wait_for_server(&mut child, &data, &name, self.timeout);
        *locked(&slot.starting) = None;
        match outcome {
            Ok(port) => {
                if slot.stopped.load(Ordering::SeqCst) {
                    kill_and_reap(&mut child, pid);
                    let _ = fs::remove_file(data.join(SERVER_FILE));
                    return Err(ServerError::Stopped {
                        id: id.as_str().to_owned(),
                    });
                }
                let running = Arc::new(Running {
                    pid,
                    port,
                    url: url(port, &token),
                    child: Mutex::new(Some(child)),
                });
                let status = status_of(id, Some(running.as_ref()));
                *state = Some(running);
                Ok(status)
            }
            Err(error) => {
                // A server that never reported is a process nobody can open: leave none behind.
                kill_and_reap(&mut child, pid);
                let _ = fs::remove_file(data.join(SERVER_FILE));
                Err(error)
            }
        }
    }

    /// Stops a plugin's settings server and waits for it (SIGTERM, SIGKILL after [`STOP_GRACE`]),
    /// then removes `data/server.json`. `true` when a process was running. The file is removed
    /// even when nothing was running: a stale one is never a fresh port.
    pub fn stop(&self, id: &PluginId) -> bool {
        let Some(slot) = self.inner.slot_of(id) else {
            let _ = fs::remove_file(server_path(&self.inner.data_dir, id));
            return false;
        };
        write_stopped(&slot);
        // Before taking `state`: a start holds it for the whole wait, and killing the pid it
        // recorded is what makes that wait fail now instead of after the timeout.
        if let Some(pid) = *locked(&slot.starting) {
            kill_session(pid);
        }
        let running = locked(&slot.state).take();
        let stopped = running.is_some();
        if let Some(running) = running {
            running.stop();
        }
        let _ = fs::remove_file(server_path(&self.inner.data_dir, id));
        stopped
    }

    /// The current state of one plugin's server; never starts anything.
    pub fn status(&self, id: &PluginId) -> Status {
        let Some(slot) = self.inner.slot_of(id) else {
            return Status::idle(id);
        };
        let mut state = locked(&slot.state);
        if let Some(running) = state.as_ref().filter(|running| running.alive()) {
            return status_of(id, Some(running.as_ref()));
        }
        // The process died since the last look: reap it now, report it as stopped.
        if let Some(dead) = state.take() {
            dead.stop();
        }
        Status::idle(id)
    }

    /// Stops every settings server. The app keeps working: the next start relaunches.
    pub fn stop_all(&self) {
        let slots: Vec<(PluginId, Arc<Slot>)> = locked(&self.inner.slots)
            .iter()
            .map(|(id, slot)| (id.clone(), slot.clone()))
            .collect();
        for (id, slot) in slots {
            stop_slot(&self.inner.data_dir, &id, &slot);
        }
    }

    pub fn is_running(&self, id: &PluginId) -> bool {
        self.inner
            .slot_of(id)
            .is_some_and(|slot| locked(&slot.state).as_ref().is_some_and(|r| r.alive()))
    }
}

fn write_stopped(slot: &Slot) {
    slot.stopped.store(true, Ordering::SeqCst);
}

fn stop_slot(data_dir: &Path, id: &PluginId, slot: &Slot) -> bool {
    write_stopped(slot);
    if let Some(pid) = *locked(&slot.starting) {
        kill_session(pid);
    }
    let running = locked(&slot.state).take();
    let stopped = running.is_some();
    if let Some(running) = running {
        running.stop();
    }
    let _ = fs::remove_file(server_path(data_dir, id));
    stopped
}

fn status_of(id: &PluginId, running: Option<&Running>) -> Status {
    match running {
        Some(running) => Status {
            id: id.as_str().to_owned(),
            running: true,
            pid: Some(running.pid),
            port: Some(running.port),
            url: Some(running.url.clone()),
        },
        None => Status::idle(id),
    }
}

/// `<dataDir>/plugins/<id>/data/server.json`.
pub fn server_path(data_dir: &Path, id: &PluginId) -> PathBuf {
    data_dir
        .join(super::DIR)
        .join(id.as_str())
        .join(super::DATA_DIR)
        .join(SERVER_FILE)
}

/// The URL the browser panel opens. The token travels only here.
fn url(port: u16, token: &str) -> String {
    format!("http://127.0.0.1:{port}/?token={token}")
}

/// Appends `&root=<folder>` unless the plugin's `scope` setting is `all`, as the legacy
/// `openPluginWindow` did. The folder is percent-encoded; the token stays untouched.
pub fn with_root(link: &str, root: &str, scope_all: bool) -> String {
    let root = root.trim();
    if scope_all || root.is_empty() {
        return link.to_owned();
    }
    format!("{link}&root={}", percent_encode(root))
}

/// Everything outside RFC 3986's unreserved set is escaped.
fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(*byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(*byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// [`TOKEN_BYTES`] random bytes from the kernel, lowercase hex. The value is never logged and
/// never returned outside the URL.
pub fn token_hex() -> Result<String, ServerError> {
    let mut bytes = [0u8; TOKEN_BYTES];
    fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let mut out = String::with_capacity(TOKEN_BYTES * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    Ok(out)
}

/// The whole environment of one settings server. Pure: a test asserts the map.
pub fn server_env(
    manifest: &Plugin,
    data: &Path,
    host: &Host,
    language: &str,
    config: &PluginConfig,
    secrets: &[(String, String)],
    port: u16,
    token: &str,
) -> BTreeMap<String, String> {
    let mut env = plugin_env(manifest, data, host, language, config, secrets);
    // After the allowlist, so neither a declared variable nor a secret can replace them.
    env.insert("PORT".to_owned(), port.to_string());
    env.insert("ADA_PLUGIN_TOKEN".to_owned(), token.to_owned());
    env.insert("HFR_TOKEN".to_owned(), token.to_owned());
    env
}

/// The `port` setting, or 0 so the plugin picks one. An empty or `0` value is "auto", as the
/// legacy's fallback; anything that is not a whole number in `1..=65535` is refused (the legacy
/// silently used 0, which hid a typo).
pub fn port_setting(manifest: &Plugin, config: &PluginConfig) -> Result<u16, ServerError> {
    let Some(field) = manifest
        .settings
        .iter()
        .find(|field| field.id == "port" && field.kind != PluginSettingType::Secret)
    else {
        return Ok(0);
    };
    let value = config
        .values
        .get("port")
        .cloned()
        .or_else(|| field.default.as_ref().map(|default| default.to_json()));
    let Some(value) = value else {
        return Ok(0);
    };
    let text = match value {
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.trim().to_owned(),
        other => return Err(ServerError::InvalidPort {
            value: other.to_string(),
        }),
    };
    if text.is_empty() {
        return Ok(0);
    }
    let Ok(number) = text.parse::<f64>() else {
        return Err(ServerError::InvalidPort { value: text });
    };
    if number == 0.0 {
        return Ok(0);
    }
    if !(1.0..=65535.0).contains(&number) || number.fract() != 0.0 {
        return Err(ServerError::InvalidPort { value: text });
    }
    Ok(number as u16)
}

/// Whether the plugin's `scope` setting is `all`, which keeps `root` out of the URL.
pub fn scope_is_all(manifest: &Plugin, config: &PluginConfig) -> bool {
    let declared = manifest
        .settings
        .iter()
        .find(|field| field.id == "scope" && field.kind != PluginSettingType::Secret);
    let value = config
        .values
        .get("scope")
        .cloned()
        .or_else(|| declared.and_then(|field| field.default.as_ref().map(|default| default.to_json())));
    matches!(value, Some(Value::String(ref scope)) if scope == "all")
}

fn read_secrets(
    keyring: Option<&dyn Keyring>,
    manifest: &Plugin,
    id: &PluginId,
    config: &PluginConfig,
) -> Vec<(String, String)> {
    if !config.secrets_granted() {
        return Vec::new();
    }
    let Some(keyring) = keyring else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for field in &manifest.settings {
        if field.kind != PluginSettingType::Secret {
            continue;
        }
        // A keyring failure is not a start failure: the server still runs without that value.
        if let Ok(Some(value)) = super::config::read_secret(keyring, id, &field.id) {
            out.push((field.secret_env(), value));
        }
    }
    out
}

/// Polls the child and `data/server.json` until the deadline. The exit check runs first, as the
/// legacy did, so a server that died is reported as such and not as a timeout.
fn wait_for_server(
    child: &mut Child,
    data: &Path,
    name: &str,
    timeout: Duration,
) -> Result<u16, ServerError> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            let code = status
                .code()
                .map(|code| code.to_string())
                .unwrap_or_else(|| "a signal".to_owned());
            return Err(ServerError::Exited {
                name: name.to_owned(),
                code,
            });
        }
        if let Some(port) = read_port(data)? {
            return Ok(port);
        }
        if Instant::now() >= deadline {
            return Err(ServerError::Timeout {
                name: name.to_owned(),
            });
        }
        thread::sleep(POLL);
    }
}

/// The port in `data/server.json`, contained in `data/`. `Ok(None)` means "not ready yet": a
/// missing file, a half-written one or a JSON body without a port. A file that resolves outside
/// the folder is an error, never a retry.
fn read_port(data: &Path) -> Result<Option<u16>, ServerError> {
    let root = data.canonicalize()?;
    let candidate = root.join(SERVER_FILE);
    // Missing, or a dangling symlink: the plugin has not written it yet.
    let Ok(resolved) = candidate.canonicalize() else {
        return Ok(None);
    };
    if !resolved.starts_with(&root) {
        return Err(ServerError::Uncontained);
    }
    let metadata = fs::metadata(&resolved)?;
    if !metadata.is_file() {
        return Err(ServerError::NotAFile);
    }
    if metadata.len() > MAX_SERVER_FILE {
        return Err(ServerError::ServerFileTooLarge);
    }
    let text = fs::read_to_string(&resolved)?;
    let Ok(document) = serde_json::from_str::<Value>(&text) else {
        return Ok(None);
    };
    let port = document
        .get("port")
        .and_then(Value::as_u64)
        .filter(|port| (1..=65535).contains(port))
        .map(|port| port as u16);
    Ok(port)
}

fn ensure_private(path: &Path) -> Result<(), ServerError> {
    crate::platform::fs::create_dir_all_private(path)?;
    Ok(())
}

/// True when the process has exited, looked at without reaping it.
fn has_exited(pid: u32) -> bool {
    matches!(
        crate::platform::process::peek_child_exit(pid),
        crate::platform::process::WaitState::Exited(_)
    )
}

fn kill_and_reap(child: &mut Child, pid: u32) {
    terminate_session(pid);
    let until = Instant::now() + STOP_GRACE;
    while !has_exited(pid) && Instant::now() < until {
        thread::sleep(POLL);
    }
    kill_session(pid);
    let _ = child.wait();
}

/// What one settings-server post may reach. A test or a caller with no host gets `servers: None`
/// and every post is refused.
pub struct Job {
    pub data_dir: PathBuf,
    pub database: PathBuf,
    pub keyring: Option<Arc<dyn Keyring>>,
    pub servers: Option<Arc<Servers>>,
}

impl Job {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        let data_dir = data_dir.into();
        Self {
            database: data_dir.join("ada.db"),
            data_dir,
            keyring: None,
            servers: None,
        }
    }

    pub fn with_servers(mut self, servers: Arc<Servers>) -> Self {
        self.servers = Some(servers);
        self
    }

    pub fn with_keyring(mut self, keyring: Option<Arc<dyn Keyring>>) -> Self {
        self.keyring = keyring;
        self
    }

    /// Stops one plugin's settings server. `false` when the host is not available.
    pub fn stop_server(&self, id: &PluginId) -> bool {
        self.servers
            .as_deref()
            .is_some_and(|servers| servers.stop(id))
    }

    fn servers(&self) -> Result<&Servers, ServerError> {
        self.servers.as_deref().ok_or_else(|| {
            ServerError::Malformed("the plugin server host is not available".into())
        })
    }

    fn store(&self) -> Result<PluginStore, ServerError> {
        Ok(PluginStore::open(&self.data_dir)?)
    }

    /// The configuration, read on the worker thread; a database that cannot be opened leaves the
    /// settings at their defaults instead of failing the start (the plugin store is another file).
    fn config(&self) -> Arc<dyn ConfigSource> {
        match StoreConfig::open(&self.database) {
            Ok(config) => Arc::new(config),
            Err(error) => {
                eprintln!("ADA: plugin settings are at their defaults ({error})");
                Arc::new(MemoryConfig::default())
            }
        }
    }
}

/// How a worker thread hands the reply back.
pub type Emit = Arc<dyn Fn(Value) + Send + Sync>;

/// The shell's entry point: every post runs on its own thread and answers with [`REPLY`], so the
/// spawn and the wait never sit on the event thread.
pub fn handle(action: &'static str, data: Value, job: Job, emit: Emit) {
    if !COMMANDS.contains(&action) {
        emit(reply(
            action,
            &data,
            Err(ServerError::Malformed(format!("unknown server post {action}"))),
        ));
        return;
    }
    let worker = emit.clone();
    let spawned = thread::Builder::new()
        .name("ada-plugin-server".into())
        .spawn(move || {
            let value = answer(action, &data, &job);
            worker(value);
        });
    if let Err(error) = spawned {
        emit(reply(action, &json!({}), Err(ServerError::Io(error))));
    }
}

fn answer(action: &'static str, data: &Value, job: &Job) -> Value {
    match dispatch(action, data, job) {
        Ok(result) => reply(action, data, Ok(result)),
        Err(error) => reply(action, data, Err(error)),
    }
}

fn dispatch(action: &str, data: &Value, job: &Job) -> Result<Value, ServerError> {
    match action {
        START => {
            let input: StartInput = parse(data)?;
            let id = plugin_id(&input.id)?;
            let root = input.root.unwrap_or_default();
            let root = root.trim();
            if root.chars().count() > MAX_ROOT_CHARS {
                return Err(ServerError::Malformed(format!(
                    "the project folder is longer than {MAX_ROOT_CHARS} characters"
                )));
            }
            let store = job.store()?;
            let installed = store.get(&id)?.ok_or_else(|| ServerError::NotInstalled {
                id: id.as_str().to_owned(),
            })?;
            let config = job.config();
            let status = job
                .servers()?
                .start(&store, config.as_ref(), job.keyring.as_deref(), &id)?;
            let base = status.url.clone().unwrap_or_default();
            let scope_all = scope_is_all(&installed.manifest, &config.config(&id));
            let link = with_root(&base, root, scope_all);
            let mut body = serde_json::to_value(&status)?;
            body["url"] = Value::String(link);
            Ok(body)
        }
        STOP => {
            let input: IdInput = parse(data)?;
            let id = plugin_id(&input.id)?;
            let stopped = job.stop_server(&id);
            Ok(json!({ "id": id.as_str(), "stopped": stopped }))
        }
        STATUS => {
            let input: IdInput = parse(data)?;
            let id = plugin_id(&input.id)?;
            Ok(serde_json::to_value(job.servers()?.status(&id))?)
        }
        other => Err(ServerError::Malformed(format!(
            "unknown server post {other}"
        ))),
    }
}

/// `{ rid, op, ok, result | error }`, the envelope the Plugins page uses.
fn reply(action: &str, data: &Value, outcome: Result<Value, ServerError>) -> Value {
    let rid = data.get("rid").cloned().unwrap_or(Value::Null);
    let op = action.strip_prefix("plugins.").unwrap_or(action).to_owned();
    let mut out = Map::new();
    out.insert("rid".to_owned(), rid);
    out.insert("op".to_owned(), Value::String(op));
    match outcome {
        Ok(result) => {
            out.insert("ok".to_owned(), Value::Bool(true));
            out.insert("result".to_owned(), result);
        }
        Err(error) => {
            out.insert("ok".to_owned(), Value::Bool(false));
            out.insert("error".to_owned(), Value::String(error.to_string()));
        }
    }
    Value::Object(out)
}

fn parse<T: for<'de> Deserialize<'de>>(data: &Value) -> Result<T, ServerError> {
    serde_json::from_value(data.clone()).map_err(|error| ServerError::Malformed(error.to_string()))
}

fn plugin_id(text: &str) -> Result<PluginId, ServerError> {
    PluginId::new(text.trim()).map_err(|error| ServerError::Malformed(error.to_string()))
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StartInput {
    #[serde(default, rename = "rid")]
    _rid: Value,
    id: String,
    #[serde(default)]
    root: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct IdInput {
    #[serde(default, rename = "rid")]
    _rid: Value,
    id: String,
}
