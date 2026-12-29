//! The plugin supervisor (phase P3): one MCP process per enabled plugin, started lazily the first
//! time a task needs its tools, reused while it lives, and relaunched when it died.
//!
//! The process starts in its own session/process group with the installed folder as working
//! directory: Linux runs it through the resolved `setsid` utility (no fixed path; no
//! `unsafe`/`pre_exec`); other Unix systems use the portable `process_group(0)`; Windows starts it
//! directly and stops the tree with `taskkill /T`. Stopping signals every process group of that
//! session, so a plugin's own children die with it. The handshake is
//! [`crate::mcp_client::Client`]'s (`initialize`, `notifications/initialized`, `tools/list`): this
//! module does not speak the protocol.
//!
//! Environment (legacy `src/main/plugins/manager.ts:699-782`): the child starts from `env_clear()`,
//! so nothing of the host is inherited. The only variables it receives are
//!
//! ```text
//! PATH                      host PATH (also used to resolve a bare command)
//! HOME                      <plugin folder>/data
//! TMPDIR                    <plugin folder>/data/tmp   (created 0700)
//! TEMP                      <plugin folder>/data/tmp   (Windows temporary variable)
//! TMP                       <plugin folder>/data/tmp   (Windows temporary variable)
//! LANG                      host LANG, or C.UTF-8
//! ADA_PLUGIN_DATA           <plugin folder>/data
//! ADA_PLUGIN_LANGUAGE       interface language
//! ADA_PLUGIN_CONFIG         JSON of the non-secret settings, defaults applied
//! HFR_PLUGIN_DATA           alias of ADA_PLUGIN_DATA
//! HFR_PLUGIN_LANGUAGE       alias of ADA_PLUGIN_LANGUAGE
//! HFR_PLUGIN_CONFIG         alias of ADA_PLUGIN_CONFIG
//! <capabilities.env name>   copied from the host only when it is set and not sensitive
//!                            (`*KEY*`, `*TOKEN*`, `*SECRET*`, `*PASSWORD*`, ... are refused)
//! <secret env>              one per secret setting, only with the `secrets` grant
//! ```
//!
//! IMPORTANT: The `ADA_PLUGIN_*` and `HOME`/`TMPDIR`/`TEMP`/`TMP`/`PATH`/`LANG` names are reserved: a
//! `capabilities.env` entry or a secret cannot overwrite them. The legacy let a secret shadow
//! `HOME`; the plugin folder is the sandbox boundary this phase must keep.
//!
//! A secret's variable is `setting.env`, or the setting id uppercased when it declares none
//! (legacy `field.env ?? ID.upper()`). Every value read from the keyring is registered in the
//! plugin's [`Redactor`] *before* the process is spawned, and the stderr ring stores lines already
//! redacted, so `logs` can never hand a secret back to the app.
//!
//! Concurrency: every plugin has a slot whose state lock is held for the whole launch (spawn plus
//! handshake), so two callers never launch twice. `call` clones the live client and drops the lock
//! before writing: no lock is held while a call waits. `stop` signals the session without waiting
//! for that lock (it kills the pid recorded in `starting` first), so a stop never queues behind a
//! call; the call in flight fails with [`crate::mcp_client::Error::Closed`], the slot is emptied, and the next
//! `start` launches a fresh process. No half-stopped state is ever observed: `state` is set only
//! after a completed handshake and cleared only by `stop`.
//!
//! Blocking: `start`, `call`, `stop` and `usage` block the calling thread (a handshake, a tool that
//! may run for half an hour, a 2 s grace). Call them from a worker, never from the UI thread.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ada_domain::{Plugin, PluginId, PluginKind, PluginSettingType};
use ada_store::{Keyring, Store, StoreError};
use serde::Serialize;
use serde_json::{Map, Value};

use super::config::{PluginConfig, read_config, read_secret};
use super::store::{InstalledPlugin, PluginStore, PluginStoreError};
use crate::mcp_client::{Client, ServerInfo, Tool, ToolResult};
use crate::terminal::{kill_session, terminate_session};

/// `initialize` and `notifications/initialized`. A plugin that cannot answer in this time is dead
/// as far as the turn is concerned.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// `tools/list`. The legacy control timeout, `src/main/plugins/mcp.ts:30`.
pub const CONTROL_TIMEOUT: Duration = Duration::from_secs(20);
/// One `tools/call`: a plugin analysis may run for half an hour (legacy `TOOL_TIMEOUT`, `:32`).
pub const TOOL_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// After `SIGTERM`, the process gets this long before the rest of its session is killed.
pub const STOP_GRACE: Duration = Duration::from_secs(2);
/// Lines kept per plugin (legacy runtime ring, `manager.ts:757`).
pub const LOG_LINES: usize = 500;
/// A longer stderr line is cut, as the legacy did (`slice(0, 1000)`).
pub const LOG_LINE_CHARS: usize = 1_000;
/// A secret shorter than this is not registered for redaction (legacy `registerSecret`).
pub const MIN_SECRET_CHARS: usize = 8;
/// What replaces a secret in a log line.
pub const MASK: &str = "[redacted]";
const POLL: Duration = Duration::from_millis(10);

/// Variables the host sets and neither `capabilities.env` nor a secret may replace.
const RESERVED: [&str; 12] = [
    "PATH",
    "HOME",
    "TMPDIR",
    "TEMP",
    "TMP",
    "LANG",
    "ADA_PLUGIN_DATA",
    "ADA_PLUGIN_LANGUAGE",
    "ADA_PLUGIN_CONFIG",
    "HFR_PLUGIN_DATA",
    "HFR_PLUGIN_LANGUAGE",
    "HFR_PLUGIN_CONFIG",
];

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug, thiserror::Error)]
pub enum RuntimeError {
    #[error(transparent)]
    Store(#[from] PluginStoreError),
    #[error(transparent)]
    Database(#[from] StoreError),
    #[error("plugin {id} is not installed")]
    NotInstalled { id: String },
    #[error("plugin {id} is disabled")]
    Disabled { id: String },
    #[error("plugin {id} is not an MCP plugin")]
    NotMcp { id: String },
    #[error("plugin {id} declares no stdio transport")]
    NoTransport { id: String },
    #[error("plugin command {command} is not an executable file in the plugin folder or its PATH")]
    CommandNotFound { command: String },
    #[error("cannot start {command}: {source}")]
    Spawn {
        command: String,
        #[source]
        source: std::io::Error,
    },
    #[error("plugin {id} was stopped while it was starting")]
    Stopped { id: String },
    #[error("the app is closing; plugin {id} was not started")]
    Closed { id: String },
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Mcp(#[from] crate::mcp_client::Error),
}

/// A running plugin: its process, its client and the tools it listed at the handshake.
#[derive(Debug, Clone)]
pub struct Status {
    pub id: PluginId,
    pub pid: u32,
    pub protocol_version: String,
    pub server: String,
    pub version: String,
    pub tools: Vec<Tool>,
}

impl Status {
    pub fn tool(&self, name: &str) -> Option<&Tool> {
        self.tools.iter().find(|tool| tool.name == name)
    }
}

/// The host values a launch may copy. [`Host::current`] reads the process environment; a test
/// builds its own so no assertion depends on the machine.
#[derive(Debug, Clone, Default)]
pub struct Host {
    /// `PATH` the plugin receives and the one a bare command is resolved in.
    pub path: Option<String>,
    /// `LANG` the plugin receives.
    pub lang: Option<String>,
    /// Every host variable; only the names `capabilities.env` declares are copied from here.
    pub vars: BTreeMap<String, String>,
}

impl Host {
    /// The real process environment, read once.
    pub fn current() -> Self {
        Self::from_vars(std::env::vars().collect())
    }

    /// A host built from an explicit environment (tests, or a caller that snapshots it).
    pub fn from_vars(vars: BTreeMap<String, String>) -> Self {
        Self {
            path: vars.get("PATH").cloned(),
            lang: vars.get("LANG").cloned(),
            vars,
        }
    }
}

/// Where a launch reads the non-secret settings and the grants. Thread-safe on purpose: a launch
/// happens on a worker thread while the app entity keeps its own database connection.
pub trait ConfigSource: Send + Sync {
    /// The stored configuration; an empty one when nothing was saved (legacy
    /// `readPluginConfig` defaults). A read failure should also read as empty.
    fn config(&self, id: &PluginId) -> PluginConfig;
}

/// Configuration held in memory: the tests use it, and a caller may snapshot the database into it.
#[derive(Debug, Default)]
pub struct MemoryConfig {
    configs: Mutex<HashMap<PluginId, PluginConfig>>,
}

impl MemoryConfig {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&self, id: &PluginId, config: PluginConfig) {
        locked(&self.configs).insert(id.clone(), config);
    }
}

impl ConfigSource for MemoryConfig {
    fn config(&self, id: &PluginId) -> PluginConfig {
        locked(&self.configs).get(id).cloned().unwrap_or_default()
    }
}

/// The `plugin.config.<id>` settings row of a database connection owned here.
#[derive(Debug)]
pub struct StoreConfig {
    store: Mutex<Store>,
}

impl StoreConfig {
    pub fn new(store: Store) -> Self {
        Self {
            store: Mutex::new(store),
        }
    }

    /// Opens `<dataDir>/ada.db`. Never share this connection with the app entity: two
    /// connections to the same file are fine for the read this does, one shared connection is not.
    pub fn open(database: &Path) -> Result<Self, StoreError> {
        Ok(Self::new(Store::open(database)?))
    }
}

impl ConfigSource for StoreConfig {
    fn config(&self, id: &PluginId) -> PluginConfig {
        read_config(&locked(&self.store), id).unwrap_or_default()
    }
}

/// What a [`Supervisor`] needs from its owner.
#[derive(Clone)]
pub struct Deps {
    /// The app's data directory; the store lives in `<dataDir>/plugins`.
    pub data_dir: PathBuf,
    pub config: Arc<dyn ConfigSource>,
    /// The keyring the secret settings live in. Without one no secret reaches a plugin.
    pub keyring: Option<Arc<dyn Keyring>>,
    pub host: Host,
    /// `ADA_PLUGIN_LANGUAGE` for the next launch. [`Supervisor::set_language`] updates it.
    pub language: String,
}

impl Deps {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            config: Arc::new(MemoryConfig::new()),
            keyring: None,
            host: Host::current(),
            language: "en".to_owned(),
        }
    }

    pub fn with_config(mut self, config: Arc<dyn ConfigSource>) -> Self {
        self.config = config;
        self
    }

    pub fn with_keyring(mut self, keyring: Arc<dyn Keyring>) -> Self {
        self.keyring = Some(keyring);
        self
    }

    pub fn with_host(mut self, host: Host) -> Self {
        self.host = host;
        self
    }

    pub fn with_language(mut self, language: impl Into<String>) -> Self {
        self.language = language.into();
        self
    }
}

/// The stderr lines of one plugin, newest last, already redacted.
#[derive(Debug, Default)]
struct Logs {
    lines: Mutex<VecDeque<String>>,
}

impl Logs {
    fn push(&self, line: impl AsRef<str>) {
        let text: String = line.as_ref().chars().take(LOG_LINE_CHARS).collect();
        if text.trim().is_empty() {
            return;
        }
        let mut lines = locked(&self.lines);
        if lines.len() >= LOG_LINES {
            lines.pop_front();
        }
        lines.push_back(text);
    }

    fn snapshot(&self) -> Vec<String> {
        locked(&self.lines).iter().cloned().collect()
    }
}

/// Masks the values of this plugin's secrets, before [`ada_store::redact::redact_text`]'s token
/// shapes. One redactor per plugin: a value of plugin A never masks text of plugin B.
#[derive(Debug, Default)]
pub struct Redactor {
    secrets: Mutex<Vec<String>>,
}

impl Redactor {
    /// Registers an exact value. Values shorter than [`MIN_SECRET_CHARS`] are ignored so ordinary
    /// words are not masked (legacy `registerSecret`).
    pub fn register(&self, value: &str) {
        if value.chars().count() < MIN_SECRET_CHARS {
            return;
        }
        let mut secrets = locked(&self.secrets);
        if secrets.iter().any(|known| known == value) {
            return;
        }
        secrets.push(value.to_owned());
        // Longest first, so one secret contained in another is not masked halfway.
        secrets.sort_by(|a, b| b.len().cmp(&a.len()));
    }

    pub fn redact(&self, text: &str) -> String {
        let mut out = ada_store::redact::redact_text(text);
        for secret in locked(&self.secrets).iter() {
            if out.contains(secret.as_str()) {
                out = out.replace(secret.as_str(), MASK);
            }
        }
        out
    }
}

/// CPU and RSS of a process tree, as the portable process probe reports them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessUsage {
    /// Processes in the tree, the plugin's own included.
    pub count: usize,
    /// Percent of one core summed over the tree, measured against the previous sample.
    pub cpu: f32,
    /// Resident set size summed over the tree, in MiB.
    pub memory_mb: f32,
}

/// One plugin's slot: the launch lock, the live process and what outlives a stop.
#[derive(Debug, Default)]
struct Slot {
    /// Held for the whole launch. `None` when the plugin is not running.
    state: Mutex<Option<Arc<Running>>>,
    /// The pid between its spawn and the end of the handshake, so a stop can signal it without
    /// waiting for `state`.
    starting: Mutex<Option<u32>>,
    /// A stop arrived: a launch that was in flight must not be kept.
    stopped: AtomicBool,
    logs: Arc<Logs>,
    redactor: Arc<Redactor>,
}

/// A plugin that completed its handshake.
struct Running {
    pid: u32,
    client: Arc<Client>,
    child: Mutex<Option<Child>>,
    drain: Mutex<Option<JoinHandle<()>>>,
    logs: Arc<Logs>,
    server: ServerInfo,
    tools: Vec<Tool>,
}

impl std::fmt::Debug for Running {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Running")
            .field("pid", &self.pid)
            .field("tools", &self.tools.len())
            .finish_non_exhaustive()
    }
}

impl Running {
    fn alive(&self) -> bool {
        !self.client.is_closed() && !has_exited(self.pid)
    }

    /// SIGTERM to the session, SIGKILL to whatever is left after [`STOP_GRACE`], then reaps. Safe to
    /// call twice and from any thread: whoever takes the child handle does the work.
    fn stop(&self) {
        let Some(mut child) = locked(&self.child).take() else {
            return;
        };
        terminate_session(self.pid);
        let until = Instant::now() + STOP_GRACE;
        while !has_exited(self.pid) && Instant::now() < until {
            std::thread::sleep(POLL);
        }
        // A process that ignored SIGTERM, and every descendant still in the session, dies here.
        kill_session(self.pid);
        if child.wait().is_err() {
            self.logs.push("the process could not be reaped");
        }
        finish_drain(self.drain.lock().unwrap_or_else(PoisonError::into_inner).take());
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Inner {
    store: PluginStore,
    config: Arc<dyn ConfigSource>,
    keyring: Option<Arc<dyn Keyring>>,
    host: Host,
    language: Mutex<String>,
    slots: Mutex<HashMap<PluginId, Arc<Slot>>>,
    /// Last CPU sample per pid, for the percentage between two `usage` calls.
    previous: Mutex<HashMap<u32, (u64, Instant)>>,
    /// Set by [`Supervisor::close`]: the app is leaving, so nothing new may start.
    closed: AtomicBool,
}

impl Inner {
    fn slot(&self, id: &PluginId) -> Arc<Slot> {
        locked(&self.slots)
            .entry(id.clone())
            .or_insert_with(|| Arc::new(Slot::default()))
            .clone()
    }

    fn stop_slot(slot: &Slot) {
        slot.stopped.store(true, Ordering::SeqCst);
        if let Some(pid) = *locked(&slot.starting) {
            kill_session(pid);
        }
        let running = locked(&slot.state).take();
        if let Some(running) = running {
            running.stop();
        }
    }

    fn stop_all(&self) {
        let slots: Vec<Arc<Slot>> = {
            let mut slots = locked(&self.slots);
            self.closed.store(true, Ordering::SeqCst);
            slots.drain().map(|(_, slot)| slot).collect()
        };
        for slot in slots {
            Self::stop_slot(&slot);
        }
    }
}

impl Drop for Inner {
    /// The app closing is the last owner letting go: no plugin process outlives it.
    fn drop(&mut self) {
        self.stop_all();
    }
}

/// Every plugin process of the app. Cheap to clone; the last clone dropped stops every process.
#[derive(Clone)]
pub struct Supervisor {
    inner: Arc<Inner>,
}

impl Supervisor {
    pub fn new(deps: Deps) -> Result<Self, RuntimeError> {
        let store = PluginStore::open(&deps.data_dir)?;
        Ok(Self {
            inner: Arc::new(Inner {
                store,
                config: deps.config,
                keyring: deps.keyring,
                host: deps.host,
                language: Mutex::new(deps.language),
                slots: Mutex::default(),
                previous: Mutex::default(),
                closed: AtomicBool::new(false),
            }),
        })
    }

    /// The store over the same data directory. Use its `list`/`get`/`install`, and this
    /// supervisor's [`set_enabled`](Self::set_enabled) and [`remove`](Self::remove): those two
    /// close the process, a bare store write does not.
    pub fn store(&self) -> &PluginStore {
        &self.inner.store
    }

    /// The language the next launch tells its plugin; the app calls this when the interface
    /// language changes.
    pub fn set_language(&self, language: impl Into<String>) {
        *locked(&self.inner.language) = language.into();
    }

    /// Makes sure a live process exists for `id` (handshake and `tools/list` included) and returns
    /// its status. Blocks: call it from a worker thread.
    pub fn start(&self, id: &PluginId) -> Result<Status, RuntimeError> {
        let running = self.ensure(id)?;
        Ok(status_of(id, &running))
    }

    /// Stops a plugin's process and waits for it (SIGTERM, SIGKILL after [`STOP_GRACE`]). The logs
    /// stay readable. `true` when there was something to stop. A failure to reap is written to the
    /// plugin's log and does not fail the call.
    pub fn stop(&self, id: &PluginId) -> bool {
        let Some(slot) = locked(&self.inner.slots).get(id).cloned() else {
            return false;
        };
        // Before taking `state`: a launch holds it for the handshake, and killing the pid it
        // recorded is what makes that handshake fail now instead of after the timeout.
        slot.stopped.store(true, Ordering::SeqCst);
        if let Some(pid) = *locked(&slot.starting) {
            kill_session(pid);
        }
        match locked(&slot.state).take() {
            Some(running) => {
                running.stop();
                true
            }
            None => false,
        }
    }

    /// Stops every plugin. The app keeps working: the next `start` relaunches.
    pub fn stop_all(&self) {
        let slots: Vec<Arc<Slot>> = locked(&self.inner.slots).values().cloned().collect();
        for slot in slots {
            Inner::stop_slot(&slot);
        }
    }

    /// The app is leaving: stops every process and refuses to start another one.
    pub fn close(&self) {
        self.inner.stop_all();
    }

    pub fn is_running(&self, id: &PluginId) -> bool {
        self.slot_of(id)
            .is_some_and(|slot| locked(&slot.state).as_ref().is_some_and(|r| r.alive()))
    }

    /// The tools cached at the last handshake, or `None` when the plugin is not running. Never
    /// starts a process.
    pub fn tools(&self, id: &PluginId) -> Option<Vec<Tool>> {
        let slot = self.slot_of(id)?;
        let state = locked(&slot.state);
        state
            .as_ref()
            .filter(|running| running.alive())
            .map(|running| running.tools.clone())
    }

    /// Calls one tool of a plugin, starting it (or relaunching it) when needed. `timeout` bounds
    /// the call; [`TOOL_TIMEOUT`] is the legacy default. An `isError` result is returned as such:
    /// turning it into a tool error is the turn's job, not the supervisor's.
    pub fn call(
        &self,
        id: &PluginId,
        tool: &str,
        arguments: Value,
        timeout: Duration,
    ) -> Result<ToolResult, RuntimeError> {
        let running = self.ensure(id)?;
        Ok(running.client.call_tool(tool, arguments, timeout)?)
    }

    /// The redacted stderr lines kept for `id`, oldest first (at most [`LOG_LINES`]).
    pub fn logs(&self, id: &PluginId) -> Vec<String> {
        self.slot_of(id)
            .map(|slot| slot.logs.snapshot())
            .unwrap_or_default()
    }

    /// The last `lines` entries of [`logs`](Self::logs).
    pub fn logs_tail(&self, id: &PluginId, lines: usize) -> Vec<String> {
        let all = self.logs(id);
        let from = all.len().saturating_sub(lines);
        all[from..].to_vec()
    }

    /// CPU and RSS of the plugin's process and every descendant, read from the portable process
    /// probe now. Zeroes when the plugin is not running or the probe cannot read the table. The
    /// panel calls it when it is open, never on every refresh.
    pub fn usage(&self, id: &PluginId) -> ProcessUsage {
        let Some(pid) = self.pid_of(id) else {
            return ProcessUsage::default();
        };
        measure(&self.inner.previous, pid)
    }

    /// Turns a plugin on or off. Turning it off closes its process first, so nothing keeps running
    /// writes into a plugin the user disabled (legacy `manager.ts:142-150`).
    pub fn set_enabled(
        &self,
        id: &PluginId,
        enabled: bool,
    ) -> Result<InstalledPlugin, RuntimeError> {
        let installed = self.inner.store.set_enabled(id, enabled)?;
        if !enabled {
            self.stop(id);
        }
        Ok(installed)
    }

    /// Removes a plugin: the process is closed before the folder goes away (legacy `:152-157`).
    pub fn remove(&self, id: &PluginId) -> Result<bool, RuntimeError> {
        self.stop(id);
        Ok(self.inner.store.remove(id)?)
    }

    /// A configuration save closes the process, so the next launch reads the new values and the new
    /// secrets (legacy `manager.ts:396-399`). Call it after
    /// [`super::config::save_config`] returns. `true` when a process was stopped.
    pub fn config_saved(&self, id: &PluginId) -> bool {
        self.stop(id)
    }

    fn slot_of(&self, id: &PluginId) -> Option<Arc<Slot>> {
        locked(&self.inner.slots).get(id).cloned()
    }

    fn pid_of(&self, id: &PluginId) -> Option<u32> {
        let slot = self.slot_of(id)?;
        let state = locked(&slot.state);
        let running = state.as_ref()?;
        if has_exited(running.pid) {
            return None;
        }
        Some(running.pid)
    }

    /// The launch path: reuse a live process, relaunch a dead one, and never launch the same plugin
    /// twice. See the module docs for the locks.
    fn ensure(&self, id: &PluginId) -> Result<Arc<Running>, RuntimeError> {
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RuntimeError::Closed { id: id.to_string() });
        }
        let slot = self.inner.slot(id);
        let mut state = locked(&slot.state);
        if let Some(running) = state.as_ref().filter(|running| running.alive()) {
            return Ok(running.clone());
        }
        // It died since the last look: reap it, then launch a new one below.
        if let Some(dead) = state.take() {
            dead.stop();
        }
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(RuntimeError::Closed { id: id.to_string() });
        }
        slot.stopped.store(false, Ordering::SeqCst);
        let installed = self
            .inner
            .store
            .get(id)?
            .ok_or_else(|| RuntimeError::NotInstalled {
                id: id.to_string(),
            })?;
        if !installed.enabled {
            return Err(RuntimeError::Disabled {
                id: id.to_string(),
            });
        }
        if installed.manifest.kind != PluginKind::Mcp {
            return Err(RuntimeError::NotMcp {
                id: id.to_string(),
            });
        }
        let running = Arc::new(launch(&self.inner, &slot, id, &installed)?);
        if slot.stopped.load(Ordering::SeqCst) {
            // A stop came in while launching: leave nothing behind.
            running.stop();
            return Err(RuntimeError::Stopped {
                id: id.to_string(),
            });
        }
        *state = Some(running.clone());
        Ok(running)
    }
}

fn status_of(id: &PluginId, running: &Running) -> Status {
    Status {
        id: id.clone(),
        pid: running.pid,
        protocol_version: running.server.protocol_version.clone(),
        server: running.server.name.clone(),
        version: running.server.version.clone(),
        tools: running.tools.clone(),
    }
}

/// Spawns the process, starts its client and completes the handshake. Everything it starts is gone
/// when it returns an error.
fn launch(
    inner: &Inner,
    slot: &Slot,
    id: &PluginId,
    installed: &InstalledPlugin,
) -> Result<Running, RuntimeError> {
    let manifest = &installed.manifest;
    let transport = manifest
        .transport
        .as_ref()
        .ok_or_else(|| RuntimeError::NoTransport {
            id: id.to_string(),
        })?;
    let folder = installed.dir.clone();
    if !folder.is_dir() {
        return Err(RuntimeError::NotInstalled {
            id: id.to_string(),
        });
    }
    let data = inner.store.data_dir(id);
    ensure_private(&data)?;
    let tmp = data.join("tmp");
    ensure_private(&tmp)?;

    let config = inner.config.config(id);
    let secrets = read_secrets(inner, manifest, id, &config, &slot.logs);
    // Before the process exists: every line it writes is redacted from the first one.
    for (_, value) in &secrets {
        slot.redactor.register(value);
    }
    let language = locked(&inner.language).clone();
    let env = plugin_env(manifest, &data, &inner.host, &language, &config, &secrets);

    let executable = resolve_command(&transport.command, &folder, inner.host.path.as_deref())
        .ok_or_else(|| RuntimeError::CommandNotFound {
            command: transport.command.clone(),
        })?;
    let Some(invocation) =
        super::command::plan_for_current(&executable, &transport.args)
    else {
        return Err(RuntimeError::Spawn {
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
        &folder,
        invocation.raw_command.as_deref(),
    )
    .map_err(|message| RuntimeError::Spawn {
        command: executable.display().to_string(),
        source: std::io::Error::other(message),
    })?;
    command
        // Nothing of the host travels: only what `plugin_env` put in.
        .env_clear()
        .envs(env.iter())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|source| RuntimeError::Spawn {
        command: executable.display().to_string(),
        source,
    })?;
    let pid = child.id();
    *locked(&slot.starting) = Some(pid);
    let (Some(stdin), Some(stdout), Some(pipe)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        *locked(&slot.starting) = None;
        kill_session(pid);
        let _ = child.wait();
        return Err(RuntimeError::Spawn {
            command: executable.display().to_string(),
            source: std::io::Error::other("the process has no stdio pipes"),
        });
    };
    let drain = drain_stderr(
        id.as_str().to_owned(),
        pipe,
        slot.logs.clone(),
        slot.redactor.clone(),
    );
    let client = Arc::new(Client::new(stdout, stdin, Arc::new(|_, _| {})));
    let outcome = handshake(&client);
    *locked(&slot.starting) = None;
    let (server, tools) = match outcome {
        Ok(pair) => pair,
        Err(error) => {
            // A handshake that failed leaves a process nobody can talk to.
            let mut child = child;
            terminate_session(pid);
            let until = Instant::now() + STOP_GRACE;
            while !has_exited(pid) && Instant::now() < until {
                std::thread::sleep(POLL);
            }
            kill_session(pid);
            let _ = child.wait();
            finish_drain(drain);
            return Err(RuntimeError::Mcp(error));
        }
    };
    Ok(Running {
        pid,
        client,
        child: Mutex::new(Some(child)),
        drain: Mutex::new(drain),
        logs: slot.logs.clone(),
        server,
        tools,
    })
}

/// `initialize`, `notifications/initialized` (inside the client) and `tools/list`.
fn handshake(client: &Client) -> Result<(ServerInfo, Vec<Tool>), crate::mcp_client::Error> {
    let server = client.initialize(HANDSHAKE_TIMEOUT)?;
    let tools = client.list_tools(CONTROL_TIMEOUT)?;
    Ok((server, tools))
}

fn ensure_private(path: &Path) -> Result<(), RuntimeError> {
    fs::create_dir_all(path)?;
    crate::platform::fs::set_private_dir_mode(path)?;
    Ok(())
}

/// The environment of one launch, exactly. Pure: a test asserts the whole map.
pub fn plugin_env(
    manifest: &Plugin,
    data: &Path,
    host: &Host,
    language: &str,
    config: &PluginConfig,
    secrets: &[(String, String)],
) -> BTreeMap<String, String> {
    let data = data.to_string_lossy().into_owned();
    let tmp = Path::new(&data).join("tmp").to_string_lossy().into_owned();
    let settings = config_json(manifest, config);
    let mut env = BTreeMap::new();
    env.insert("PATH".into(), host.path.clone().unwrap_or_default());
    env.insert("HOME".into(), data.clone());
    env.insert("TMPDIR".into(), tmp.clone());
    env.insert("TEMP".into(), tmp.clone());
    env.insert("TMP".into(), tmp);
    env.insert(
        "LANG".into(),
        host.lang.clone().unwrap_or_else(|| "C.UTF-8".to_owned()),
    );
    env.insert("ADA_PLUGIN_DATA".into(), data.clone());
    env.insert("ADA_PLUGIN_LANGUAGE".into(), language.to_owned());
    env.insert("ADA_PLUGIN_CONFIG".into(), settings.clone());
    // The legacy aliases, so a plugin written for HFR keeps working.
    env.insert("HFR_PLUGIN_DATA".into(), data);
    env.insert("HFR_PLUGIN_LANGUAGE".into(), language.to_owned());
    env.insert("HFR_PLUGIN_CONFIG".into(), settings);
    for name in &manifest.capabilities.env {
        if RESERVED.contains(&name.as_str()) || ada_domain::is_sensitive_env_name(name) {
            continue;
        }
        if let Some(value) = host.vars.get(name) {
            env.insert(name.clone(), value.clone());
        }
    }
    for (name, value) in secrets {
        if RESERVED.contains(&name.as_str()) {
            continue;
        }
        env.insert(name.clone(), value.clone());
    }
    env
}

/// `ADA_PLUGIN_CONFIG`: the non-secret settings with their defaults applied, as the legacy built
/// them (`values[id] ?? default ?? ""`). A secret never appears here.
pub fn config_json(manifest: &Plugin, config: &PluginConfig) -> String {
    let mut values = Map::new();
    for field in &manifest.settings {
        if field.kind == PluginSettingType::Secret {
            continue;
        }
        let value = config
            .values
            .get(&field.id)
            .cloned()
            .or_else(|| field.default.as_ref().map(|default| default.to_json()))
            .unwrap_or_else(|| Value::String(String::new()));
        values.insert(field.id.clone(), value);
    }
    Value::Object(values).to_string()
}

/// The secrets the grant allows, as `(variable, value)`. A keyring failure is a log line, not a
/// launch failure: a plugin still starts without the secret it cannot read.
fn read_secrets(
    inner: &Inner,
    manifest: &Plugin,
    id: &PluginId,
    config: &PluginConfig,
    logs: &Logs,
) -> Vec<(String, String)> {
    if !config.secrets_granted() {
        return Vec::new();
    }
    let Some(keyring) = &inner.keyring else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for field in &manifest.settings {
        if field.kind != PluginSettingType::Secret {
            continue;
        }
        match read_secret(&**keyring, id, &field.id) {
            Ok(Some(value)) => out.push((field.secret_env(), value)),
            Ok(None) => {}
            Err(error) => logs.push(format!("secret {} could not be read: {error}", field.id)),
        }
    }
    out
}

/// The executable a transport names: a command with a separator must stay inside the plugin
/// folder (absolute paths are checked for containment too); a bare name is looked up in the PATH
/// the plugin receives with the OS separator, `PATHEXT` on Windows and per-OS executability.
pub fn resolve_command(command: &str, folder: &Path, path: Option<&str>) -> Option<PathBuf> {
    super::command::resolve_command_current(command, folder, path)
}

fn drain_stderr(
    plugin_id: String,
    pipe: std::process::ChildStderr,
    logs: Arc<Logs>,
    redactor: Arc<Redactor>,
) -> Option<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("plugin-stderr".into())
        .spawn(move || {
            let mut reader = BufReader::new(pipe);
            let mut buf = Vec::new();
            loop {
                buf.clear();
                match reader.read_until(b'\n', &mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let text = String::from_utf8_lossy(&buf);
                        for line in text.lines() {
                            let line = line.trim();
                            if !line.is_empty() {
                                let redacted = redactor.redact(line);
                                crate::plugins::trace::record(&plugin_id, &redacted, None);
                                logs.push(redacted);
                            }
                        }
                    }
                }
            }
        })
        .ok()
}

/// A descendant that left the session could hold the pipe open: never wait for it forever.
fn finish_drain(drain: Option<JoinHandle<()>>) {
    let Some(drain) = drain else { return };
    let until = Instant::now() + Duration::from_millis(500);
    while !drain.is_finished() && Instant::now() < until {
        std::thread::sleep(POLL);
    }
    if drain.is_finished() {
        let _ = drain.join();
    }
}

/// True when the process has exited, looked at without reaping it: the zombie keeps its pid (and
/// its session id) reserved until the session is done.
fn has_exited(pid: u32) -> bool {
    matches!(
        crate::platform::process::peek_child_exit(pid),
        crate::platform::process::WaitState::Exited(_)
    )
}

fn proc_rows() -> Option<Vec<crate::platform::procs::ProcessRow>> {
    crate::platform::procs::process_table()
}

fn tree_pids(rows: &[crate::platform::procs::ProcessRow], root: u32) -> BTreeSet<u32> {
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for row in rows {
        children.entry(row.ppid).or_default().push(row.pid);
    }
    let mut seen = BTreeSet::from([root]);
    let mut queue = VecDeque::from([root]);
    while let Some(pid) = queue.pop_front() {
        for child in children.get(&pid).into_iter().flatten() {
            if seen.insert(*child) {
                queue.push_back(*child);
            }
        }
    }
    seen
}

/// Reads the whole tree now and turns it into a percentage against the previous sample. CPU is
/// zero on the first sample, which is honest: nothing was measured yet. When the probe cannot
/// read the table the usage stays zero without inventing consumption.
fn measure(previous: &Mutex<HashMap<u32, (u64, Instant)>>, root: u32) -> ProcessUsage {
    let Some(rows) = proc_rows() else {
        return ProcessUsage::default();
    };
    let owned = tree_pids(&rows, root);
    let now = Instant::now();
    let mut next = HashMap::with_capacity(rows.len());
    let mut count = 0;
    let mut cpu = 0.0;
    let mut kb = 0;
    let mut last = locked(previous);
    for row in &rows {
        if let Some(ticks) = row.cpu_ticks {
            next.insert(row.pid, (ticks, now));
        }
        if !owned.contains(&row.pid) {
            continue;
        }
        count += 1;
        kb += row.rss_kb.unwrap_or(0);
        if let (Some(ticks), Some((old_ticks, at))) = (row.cpu_ticks, last.get(&row.pid)) {
            let seconds = now.duration_since(*at).as_secs_f64();
            if seconds > 0.0 && ticks >= *old_ticks {
                cpu +=
                    ((ticks - old_ticks) as f64 / crate::platform::procs::CPU_TICKS_PER_SECOND / seconds)
                        * 100.0;
            }
        }
    }
    *last = next;
    ProcessUsage {
        count,
        cpu: round1(cpu),
        memory_mb: round1(kb as f64 / 1024.0),
    }
}

fn round1(value: f64) -> f32 {
    ((value * 10.0).round() / 10.0) as f32
}

