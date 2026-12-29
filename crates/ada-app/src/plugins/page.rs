//! The Plugins page API (phase P6): what the Plugins screen asks the host for. The page itself is
//! another branch; this module is the contract it calls.
//!
//! Every post is answered with the `plugins.reply` host event keyed by the `rid` the post carried,
//! the same shape [`super::panel`] uses:
//!
//! ```text
//! { rid, op, ok, plugin? | plugins? | result?, error? }
//! ```
//!
//! `op` is the suffix of the post (`list`, `install.folder`, `registry.search`, `install.registry`,
//! `update`, `update.check`, `enable`, `remove`, `test`, `logs`, `usage`, `config`). `plugin` is one installed
//! plugin, `plugins` an array of them (or of registry entries), and `result` everything else. A
//! post that changes the store or a runtime is additionally reported to the shell as *changed*, so
//! it re-reads the installed list and sends the `plugins` event (the same event the rail listens
//! to). The reply never renders the snapshot.
//!
//! ```text
//! plugins.list             {}                              -> plugins: [Installed]
//! plugins.install.folder   { path }                        -> plugin: Installed            (changed)
//! plugins.registry.search  { url?, query? }                -> plugins: [SearchEntry], result: { url, count }
//! plugins.install.registry { id, version? }                -> plugin: Installed, result: { url, version } (changed)
//! plugins.update           { id }                          -> plugin: Installed, result: { from, to, url, source, stopped } (changed)
//! plugins.update.check     { id }                          -> result: { status, current, latest?, pageUrl?, error? }
//! plugins.enable           { id, enabled }                 -> plugin: Installed            (changed)
//! plugins.remove           { id }                          -> result: { id, removed }      (changed when removed)
//! plugins.test             { id }                          -> result: { ok, id, pid, protocolVersion, server, version, tools }
//! plugins.logs             { id }                          -> result: { id, lines: [String] }
//! plugins.usage            { id? }                         -> result: { plugins: [{ id, running, usage, services }] }
//! plugins.config           { id, patch? }                  -> result: { config }   (same shape as plugin.panel.config)
//! ```
//!
//! The settings server has its own posts (`plugins.server.start|stop|status`) in [`super::server`];
//! they answer with the same `plugins.reply` envelope and `op: server.start|server.stop|server.status`.
//!
//! ## Installed entries
//!
//! `Installed` is the store record plus what the page shows: `id, name, version, kind, description,
//! enabled, signed, digest, installedAt, dir` and the manifest summary (`tools`, `prompts`, `hooks`,
//! `settings`, `services`, `server`, `capabilities`, `surfaces`, `panel`, `settingsPage`, `update`,
//! `checksum`, `minAppVersion`, `defaultEnabled`). The counters stay for the page's stats; the
//! catalog itself travels too (`settingFields`, `promptEntries`), so the configuration editor is
//! built from what the plugin declares and never from guessed fields. Capabilities are declarative,
//! not a sandbox: the page says so, and this module does not pretend otherwise.
//!
//! ## Decisions this phase takes
//!
//! * A folder install is `signed: false` by definition: the person picked the folder, there is no
//!   publisher key involved. The manifest is read and validated again before the store copies
//!   anything, so the id is known even when nothing is installed yet.
//! * `plugins.update` takes the path the manifest declares. With `update.repo` it reads the GitHub
//!   release feed ([`super::updates`]): the channel from settings, the release of that channel, the
//!   tar.gz asset (with its `{version}` template), the SHA-256 from `asset.digest` or a checksums
//!   file, the registry's safe extraction and the manifest id; then the store installs with
//!   `signed: false`. Without `update.repo` it is the registry path: the index is read to compare
//!   the newest version with the installed one, and only when it is newer is that exact version
//!   installed (the install reads the index again, so the signature and the artifact checks never
//!   depend on the comparison).
//! * `plugins.update.check` answers the feed without installing: `available`, `latest`, `error`
//!   (with the reason) or `unavailable` (no `update.repo`). Only an unknown id is a failed post; a
//!   feed that cannot be read is the `error` status, which is what the page shows.
//! * `plugins.registry.search` computes `signed` from the presence of the index `signature`, not
//!   from a verified one: verifying needs the artifact, and the phase asks the key to be checked at
//!   install. `updateAvailable` is a semver comparison against the installed version.
//! * Reinstalling (folder or registry) stops the runtime the previous installation was using. The
//!   stop happens after the store swap succeeded, so a failed install never kills a working plugin;
//!   a running process keeps the old inodes until it is signalled microseconds later.
//! * `plugins.test` leaves the process running when it was not running before, as the legacy did: the
//!   handshake is the check, and the supervisor's lazy start is what the next tool call reuses.
//! * `plugins.config` reuses [`super::panel`]'s reader and saver, so the reply carries exactly the
//!   `plugin.panel.config` body, secrets included as set/hint only. A successful save closes the
//!   plugin's process (the next launch reads the new values and secrets).
//! * The folder install is the only post that takes a path from the client. It is the path the
//!   person chose in the file dialog: it must be absolute, canonical, a directory, and outside
//!   `<dataDir>/plugins` (the store owns that tree). Nothing else in this module accepts a path; the
//!   panel still resolves every plugin folder from its id.
//!
//! ## Threads
//!
//! Every post is blocking somewhere (disk, network, a child process). [`handle`] runs each on its
//! own thread and reports back through `emit`: the shell never calls one from its event thread.
//!
//! ## The settings server
//!
//! `plugins.enable` (off), `plugins.remove`, `plugins.config` (a save) and every reinstall stop the
//! plugin's settings server as well as its MCP process ([`super::server`]): a disabled or removed
//! plugin must not keep an HTTP server serving its old files, and a saved configuration must be
//! what the next start reads.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;

use ada_domain::{
    Plugin, PluginCapabilities, PluginId, PluginSetting, PluginSettingsPage, PluginSurface,
    PluginUpdate, PromptEntry, parse_version,
};
use ada_store::{Keyring, Store};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::config::{ConfigPatch, PluginConfigView};
use super::panel::{self, PanelError, PanelSummary};
use super::registry::{self, RegistryError, RegistrySettings};
use super::runtime::{RuntimeError, Supervisor};
use super::store::{InstallOptions, InstalledPlugin, PluginStore, PluginStoreError};
use super::updates::{self, UpdateError};
use super::APP_VERSION;

/// The posts the Plugins page sends.
pub const LIST: &str = "plugins.list";
pub const INSTALL_FOLDER: &str = "plugins.install.folder";
pub const REGISTRY_SEARCH: &str = "plugins.registry.search";
pub const INSTALL_REGISTRY: &str = "plugins.install.registry";
pub const UPDATE: &str = "plugins.update";
pub const UPDATE_CHECK: &str = "plugins.update.check";
pub const ENABLE: &str = "plugins.enable";
pub const REMOVE: &str = "plugins.remove";
pub const TEST: &str = "plugins.test";
pub const LOGS: &str = "plugins.logs";
pub const USAGE: &str = "plugins.usage";
pub const CONFIG: &str = "plugins.config";

/// The one host event every post is answered with.
pub const REPLY: &str = "plugins.reply";

/// Every post, for the registration in the NSH host.
pub const COMMANDS: [&str; 12] = [
    LIST,
    INSTALL_FOLDER,
    REGISTRY_SEARCH,
    INSTALL_REGISTRY,
    UPDATE,
    UPDATE_CHECK,
    ENABLE,
    REMOVE,
    TEST,
    LOGS,
    USAGE,
    CONFIG,
];

/// A folder path longer than this is refused before the filesystem sees it.
pub const MAX_PATH_CHARS: usize = 4_000;

/// How a worker thread hands the reply back: the JSON body and whether it changed the store or a
/// runtime (the shell then re-reads the list and sends the `plugins` event).
pub type Emit = Arc<dyn Fn(Value, bool) + Send + Sync>;

/// One installed plugin as the page shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Installed {
    pub id: String,
    pub name: String,
    pub version: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub enabled: bool,
    /// The folder came from the signed registry. A folder install is always `false`.
    pub signed: bool,
    /// SHA-256 of the payload, without `plugin.json`.
    pub digest: String,
    /// Epoch milliseconds.
    pub installed_at: i64,
    /// The installed folder, for the page's reveal action.
    pub dir: String,
    pub tools: usize,
    pub prompts: usize,
    pub hooks: usize,
    pub settings: usize,
    pub services: usize,
    /// The manifest's setting fields, so the page can build the configuration editor without
    /// guessing: id, label, type, group, description, env, default, options, min and max.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub setting_fields: Vec<PluginSetting>,
    /// The manifest's prompt entries, so the page can list them: file, kind, goal, targetKind,
    /// name and description.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub prompt_entries: Vec<PromptEntry>,
    /// The manifest declares a settings server.
    pub server: bool,
    /// Declarative only: a plugin is a process with the user's privileges.
    pub capabilities: PluginCapabilities,
    pub surfaces: Vec<PluginSurface>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub panel: Option<PanelSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings_page: Option<PluginSettingsPage>,
    /// The GitHub repository the manifest names for updates, when it does (P8).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub update: Option<PluginUpdate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checksum: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_app_version: Option<String>,
    pub default_enabled: bool,
}

/// One registry entry as search shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchEntry {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The newest version of the entry, by semver.
    pub version: String,
    pub installed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installed_version: Option<String>,
    /// The newest registry version is newer than the installed one.
    pub update_available: bool,
    /// The index declares a signature. It is verified at install, never here.
    pub signed: bool,
    /// How many versions the entry lists, for the page's version picker.
    pub versions: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_app_version: Option<String>,
}

/// What one page job may reach. Cheap to clone and safe to move to a worker thread: the supervisor
/// and the keyring are shared handles.
#[derive(Clone)]
pub struct Job {
    /// `<dataDir>`; the store lives in `<dataDir>/plugins`.
    pub data_dir: PathBuf,
    /// `<dataDir>/ada.db`, opened by the job for the registry settings and the configuration.
    pub database: PathBuf,
    pub keyring: Option<Arc<dyn Keyring>>,
    pub supervisor: Option<Arc<Supervisor>>,
    /// The settings servers; disabling, removing, saving configuration or reinstalling stops one.
    pub servers: Option<Arc<super::server::Servers>>,
    /// The VNC bridges (phase P7c); disabling, removing, saving configuration or reinstalling
    /// closes one, and `plugins.usage` reads the `services` a manifest declares.
    pub vnc: Option<Arc<super::vnc::Vnc>>,
    /// The `services` probe: portable process table and the previous CPU sample. `None` leaves
    /// every service unmeasured instead of failing the usage post.
    pub services: Option<Arc<super::services::Services>>,
}

impl Job {
    /// A job with nothing but a data directory; a test or a caller with no supervisor.
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        let data_dir = data_dir.into();
        Self {
            database: data_dir.join("ada.db"),
            data_dir,
            keyring: None,
            supervisor: None,
            servers: None,
            vnc: None,
            services: None,
        }
    }

    pub fn with_supervisor(mut self, supervisor: Arc<Supervisor>) -> Self {
        self.supervisor = Some(supervisor);
        self
    }

    pub fn with_servers(mut self, servers: Arc<super::server::Servers>) -> Self {
        self.servers = Some(servers);
        self
    }

    pub fn with_keyring(mut self, keyring: Option<Arc<dyn Keyring>>) -> Self {
        self.keyring = keyring;
        self
    }

    /// The store, opened here (the shell never shares its connection).
    fn store(&self) -> Result<PluginStore, PageError> {
        Ok(PluginStore::open(&self.data_dir)?)
    }

    /// Stops the plugin's process if there is a supervisor. `true` when something was running.
    fn stop(&self, id: &PluginId) -> bool {
        self.supervisor
            .as_deref()
            .is_some_and(|supervisor| supervisor.stop(id))
    }

    /// Stops the plugin's settings server if the host has one. `true` when a server was running.
    fn stop_server(&self, id: &PluginId) -> bool {
        self.servers
            .as_deref()
            .is_some_and(|servers| servers.stop(id))
    }

    /// Closes the listeners the host opened for the plugin (its settings server and its VNC
    /// bridge). A store change (disable, remove, update, reconfigure) leaves neither behind.
    fn stop_hosts(&self, id: &PluginId) -> bool {
        let server = self.stop_server(id);
        let vnc = self.vnc.as_deref().is_some_and(|vnc| vnc.stop(id));
        server || vnc
    }

    fn supervisor(&self) -> Result<&Supervisor, PageError> {
        self.supervisor
            .as_deref()
            .ok_or(PageError::NoRuntime)
    }
}

/// Failures of the page. Every one says what could not be done; none panics on bad input.
#[derive(Debug, thiserror::Error)]
pub enum PageError {
    #[error("plugin {id} is not installed")]
    NotInstalled { id: String },
    #[error("the plugin registry URL is not configured; set it in Settings first")]
    RegistryNotConfigured,
    #[error("plugin {id} is already at the newest registry version {version}")]
    UpToDate { id: String, version: String },
    #[error(transparent)]
    Update(#[from] UpdateError),
    #[error("the plugin folder is inside the plugin store; choose the folder the plugin came from")]
    StoreFolder,
    #[error("malformed request: {0}")]
    Malformed(String),
    #[error("{0}")]
    Rejected(String),
    #[error("the plugin runtime is not available")]
    NoRuntime,
    #[error(transparent)]
    Panel(#[from] PanelError),
    #[error(transparent)]
    Registry(#[from] RegistryError),
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    #[error(transparent)]
    Store(#[from] PluginStoreError),
    #[error(transparent)]
    Database(#[from] ada_store::StoreError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// The installed plugins, ordered like the store (name, then id).
pub fn list(job: &Job) -> Result<Vec<Installed>, PageError> {
    Ok(job.store()?.list()?.iter().map(installed_view).collect())
}

/// Installs or upgrades from a folder the person picked. The manifest is read and validated before
/// the store copies anything, so an invalid folder never reaches `<dataDir>/plugins`; the install is
/// unsigned by definition. A plugin that was already installed gets its runtime stopped after the
/// swap, so the next launch reads the new files.
pub fn install_folder(job: &Job, path: &str) -> Result<Installed, PageError> {
    let store = job.store()?;
    let source = source_folder(job, &store, path)?;
    let manifest = read_manifest(&source)?;
    let previous = store.get(&manifest.id)?.is_some();
    let installed = store.install(&source, InstallOptions { signed: false })?;
    if previous {
        job.stop(&installed.id);
        job.stop_hosts(&installed.id);
    }
    Ok(installed_view(&installed))
}

/// `plugins.registry.search`: the index from the post's URL or the configured one, filtered by
/// `query` against id, name and description (case-insensitive; an empty query lists the index).
/// Signatures are not verified here, only declared.
pub fn registry_search(
    job: &Job,
    url: Option<&str>,
    query: &str,
) -> Result<(Vec<SearchEntry>, String), PageError> {
    let configured = registry_settings(job)?;
    let url = match url.map(str::trim).filter(|text| !text.is_empty()) {
        Some(url) => url.to_owned(),
        None => require_registry_url(&configured)?,
    };
    let index = registry::registry_index(&url)?;
    let installed = job.store()?.list()?;
    let needle = query.trim().to_lowercase();
    let mut entries = Vec::new();
    for plugin in &index.plugins {
        if !needle.is_empty() && !matches(plugin, &needle) {
            continue;
        }
        let newest = newest_version(plugin)?;
        let previous = installed.iter().find(|entry| entry.id == plugin.id);
        entries.push(SearchEntry {
            id: plugin.id.as_str().to_owned(),
            name: plugin.name.clone(),
            description: plugin.description.clone(),
            version: newest.version.clone(),
            installed: previous.is_some(),
            installed_version: previous.map(|entry| entry.manifest.version.clone()),
            update_available: previous
                .is_some_and(|entry| is_newer(&newest.version, &entry.manifest.version)),
            signed: newest.signature.is_some(),
            versions: plugin.versions.len(),
            min_app_version: newest.min_app_version.clone(),
        });
    }
    entries.sort_by(|left, right| {
        left.name
            .to_lowercase()
            .cmp(&right.name.to_lowercase())
            .then_with(|| left.id.cmp(&right.id))
    });
    Ok((entries, url))
}

/// `plugins.install.registry`: one signed version from the configured registry. The signature is
/// verified by [`registry::install_from_registry`] before anything is downloaded; the reply carries
/// the URL and version used so the page can say where it came from.
pub fn install_registry(
    job: &Job,
    id: &PluginId,
    version: Option<&str>,
) -> Result<(Installed, String), PageError> {
    let configured = registry_settings(job)?;
    let url = require_registry_url(&configured)?;
    let store = job.store()?;
    let previous = store.get(id)?.is_some();
    let installed = registry::install_from_registry(
        &url,
        &store,
        id,
        version,
        &configured.key,
    )?;
    if previous {
        job.stop(&installed.id);
        job.stop_hosts(&installed.id);
    }
    Ok((installed_view(&installed), url))
}

/// `plugins.update.check`: the GitHub release feed's answer, without installing anything. The
/// channel is the `updateChannel` setting. A manifest with no `update.repo` answers `unavailable`;
/// a feed that cannot be read answers `error` with its reason. Only an unknown id is a failed post.
pub fn update_check(job: &Job, id: &PluginId) -> Result<updates::Check, PageError> {
    let settings = Store::open(&job.database)?;
    let store = job.store()?;
    Ok(updates::check_app(&store, &settings, id)?)
}

/// `plugins.update`: the path the manifest declares. With `update.repo` the GitHub release feed
/// ([`super::updates`]) checks the channel, the asset, the SHA-256 and the manifest id, and the
/// store installs with `signed: false`. Without it, the registry path: the index is read once and
/// the newest version is installed only when it is newer than the installed one. In both cases the
/// previous runtime and settings server are stopped after the swap.
pub fn update(
    job: &Job,
    id: &PluginId,
) -> Result<(Installed, Value), PageError> {
    let store = job.store()?;
    let current = store.get(id)?.ok_or_else(|| PageError::NotInstalled {
        id: id.to_string(),
    })?;
    if current.manifest.update.is_some() {
        let settings = Store::open(&job.database)?;
        let outcome = updates::update_app(&store, &settings, id)?;
        let stopped = job.stop(id);
        job.stop_hosts(id);
        let updates::Outcome {
            installed,
            from,
            to,
            page_url,
            repo,
        } = outcome;
        return Ok((
            installed_view(&installed),
            json!({
                "from": from,
                "to": to,
                "url": page_url,
                "repo": repo,
                "source": "github",
                "stopped": stopped,
            }),
        ));
    }
    let configured = registry_settings(job)?;
    let url = require_registry_url(&configured)?;
    let index = registry::registry_index(&url)?;
    let entry = index.plugin(id).ok_or_else(|| {
        PageError::Registry(RegistryError::NoPlugin {
            id: id.to_string(),
        })
    })?;
    let newest = newest_version(entry)?;
    if !is_newer(&newest.version, &current.manifest.version) {
        return Err(PageError::UpToDate {
            id: id.to_string(),
            version: current.manifest.version.clone(),
        });
    }
    let to = newest.version.clone();
    let installed =
        registry::install_from_registry(&url, &store, id, Some(&to), &configured.key)?;
    let stopped = job.stop(id);
    job.stop_hosts(id);
    let from = current.manifest.version;
    Ok((
        installed_view(&installed),
        json!({ "from": from, "to": to, "url": url, "source": "registry", "stopped": stopped }),
    ))
}

/// `plugins.enable`: the store flag plus the supervisor's close when the plugin is turned off (the
/// supervisor does both, so a disabled plugin never keeps a process writing into its folder).
pub fn set_enabled(
    job: &Job,
    id: &PluginId,
    enabled: bool,
) -> Result<Installed, PageError> {
    let installed = match job.supervisor.as_deref() {
        Some(supervisor) => supervisor.set_enabled(id, enabled)?,
        None => job.store()?.set_enabled(id, enabled)?,
    };
    if !enabled {
        job.stop_hosts(id);
    }
    Ok(installed_view(&installed))
}

/// `plugins.remove`: the process is closed before the folder (and its `data/`) goes away.
/// `Ok(false)` when the plugin was not installed.
pub fn remove(job: &Job, id: &PluginId) -> Result<bool, PageError> {
    // The settings server reads the folder: it goes before the store deletes it.
    job.stop_hosts(id);
    let removed = match job.supervisor.as_deref() {
        Some(supervisor) => supervisor.remove(id)?,
        None => job.store()?.remove(id)?,
    };
    Ok(removed)
}

/// `plugins.test`: a real handshake through the supervisor. The process is left running when the
/// check started it, as the legacy did; the supervisor reuses it for the next tool call.
pub fn test(job: &Job, id: &PluginId) -> Result<Value, PageError> {
    let supervisor = job.supervisor()?;
    job.store()?.get(id)?.ok_or_else(|| PageError::NotInstalled {
        id: id.to_string(),
    })?;
    let status = supervisor.start(id)?;
    let tools: Vec<Value> = status
        .tools
        .iter()
        .map(|tool| {
            json!({
                "name": tool.name,
                "description": tool.description,
                "inputSchema": tool.input_schema,
            })
        })
        .collect();
    Ok(json!({
        "ok": true,
        "id": id.as_str(),
        "pid": status.pid,
        "protocolVersion": status.protocol_version,
        "server": status.server,
        "version": status.version,
        "tools": tools,
    }))
}

/// `plugins.logs`: the redacted stderr ring of the plugin (at most the supervisor's cap), oldest
/// first. A plugin that was never started has no lines.
pub fn logs(job: &Job, id: &PluginId) -> Result<Vec<String>, PageError> {
    let supervisor = job.supervisor()?;
    job.store()?.get(id)?.ok_or_else(|| PageError::NotInstalled {
        id: id.to_string(),
    })?;
    Ok(supervisor.logs(id))
}

/// `plugins.usage`: CPU and RSS of each plugin's process tree from the portable process probe,
/// plus the `services` its manifest declares (phase P7c: a process matched by name or command
/// line, and a Docker container or compose project). With an id, that plugin; without one, every
/// installed plugin (a disabled one reports zeroes and `running: false`).
pub fn usage(job: &Job, id: Option<&PluginId>) -> Result<Value, PageError> {
    let supervisor = job.supervisor()?;
    let store = job.store()?;
    let installed: Vec<InstalledPlugin> = match id {
        Some(id) => vec![store.get(id)?.ok_or_else(|| PageError::NotInstalled {
            id: id.to_string(),
        })?],
        None => store.list()?,
    };
    let rows: Vec<Value> = installed
        .iter()
        .map(|plugin| {
            let usage = supervisor.usage(&plugin.id);
            let services = job
                .services
                .as_deref()
                .map(|probe| probe.usage(&plugin.manifest.services))
                .unwrap_or_default();
            // As the legacy: the plugin counts as running when its own tree or a declared service
            // is alive.
            let running = usage.count > 0 || services.iter().any(|service| service.running);
            json!({
                "id": plugin.id.as_str(),
                "running": running,
                "usage": usage,
                "services": services,
            })
        })
        .collect();
    Ok(json!({ "plugins": rows }))
}

/// `plugins.config`: the same body `plugin.panel.config` returns (typed values with defaults,
/// secret status, prompts and grants). A patch reuses the panel's save, so a successful save closes
/// the plugin's process and the next launch reads the new values and secrets.
pub fn config(
    job: &Job,
    id: &PluginId,
    patch: Option<Value>,
) -> Result<PluginConfigView, PageError> {
    let store = job.store()?;
    let keyring = job.keyring.as_deref();
    match patch {
        None => Ok(panel::config_read(&job.database, keyring, &store, id)?),
        Some(patch) => {
            let patch: ConfigPatch = serde_json::from_value(patch)
                .map_err(|error| PageError::Malformed(error.to_string()))?;
            let view = panel::config_save(
                &job.database,
                keyring,
                job.supervisor.as_deref(),
                &store,
                id,
                patch,
            )?;
            // The next start must read the values that were just saved.
            job.stop_hosts(id);
            Ok(view)
        }
    }
}

/// The shell's entry point: every post is answered through `emit` from its own thread, so neither
/// the disk, the network nor a plugin process can block the event thread. The reply is [`REPLY`].
pub fn handle(action: &'static str, data: Value, job: Job, emit: Emit) {
    if !COMMANDS.contains(&action) {
        emit(
            reply(
                action,
                &data,
                Err(PageError::Malformed(format!("unknown page post {action}"))),
            ),
            false,
        );
        return;
    }
    let worker = emit.clone();
    let spawned = thread::Builder::new()
        .name("ada-plugin-page".into())
        .spawn(move || {
            let (value, changed) = answer(action, &data, &job);
            worker(value, changed);
        });
    if let Err(error) = spawned {
        emit(
            reply(action, &json!({}), Err(PageError::Io(error))),
            false,
        );
    }
}

/// What a successful reply carries, so the event has one shape with a single payload key.
enum Payload {
    Plugin {
        plugin: Value,
        result: Option<Value>,
    },
    Plugins {
        plugins: Value,
        result: Option<Value>,
    },
    Result(Value),
}

/// Computes one answer and whether it changed the store or a runtime. `Err` becomes the
/// `{ rid, op, ok: false, error }` shape; no post has a panic path.
fn answer(action: &'static str, data: &Value, job: &Job) -> (Value, bool) {
    match dispatch(action, data, job) {
        Ok((payload, changed)) => (reply(action, data, Ok(payload)), changed),
        Err(error) => (reply(action, data, Err(error)), false),
    }
}

fn dispatch(
    action: &str,
    data: &Value,
    job: &Job,
) -> Result<(Payload, bool), PageError> {
    match action {
        LIST => {
            let _: ListInput = parse(data)?;
            Ok((
                Payload::Plugins {
                    plugins: json!(list(job)?),
                    result: None,
                },
                false,
            ))
        }
        INSTALL_FOLDER => {
            let input: InstallFolderInput = parse(data)?;
            let installed = install_folder(job, &input.path)?;
            Ok((
                Payload::Plugin {
                    plugin: json!(installed),
                    result: None,
                },
                true,
            ))
        }
        REGISTRY_SEARCH => {
            let input: SearchInput = parse(data)?;
            let query = input.query.as_deref().unwrap_or("");
            let (entries, url) = registry_search(job, input.url.as_deref(), query)?;
            let count = entries.len();
            Ok((
                Payload::Plugins {
                    plugins: json!(entries),
                    result: Some(json!({ "url": url, "count": count })),
                },
                false,
            ))
        }
        INSTALL_REGISTRY => {
            let input: InstallRegistryInput = parse(data)?;
            let id = plugin_id(&input.id)?;
            let (installed, url) = install_registry(job, &id, input.version.as_deref())?;
            let version = installed.version.clone();
            Ok((
                Payload::Plugin {
                    plugin: json!(installed),
                    result: Some(json!({ "url": url, "version": version })),
                },
                true,
            ))
        }
        UPDATE => {
            let input: UpdateInput = parse(data)?;
            let id = plugin_id(&input.id)?;
            let (installed, result) = update(job, &id)?;
            Ok((
                Payload::Plugin {
                    plugin: json!(installed),
                    result: Some(result),
                },
                true,
            ))
        }
        UPDATE_CHECK => {
            let input: IdInput = parse(data)?;
            let id = plugin_id(&input.id)?;
            Ok((Payload::Result(json!(update_check(job, &id)?)), false))
        }
        ENABLE => {
            let input: EnableInput = parse(data)?;
            let id = plugin_id(&input.id)?;
            let installed = set_enabled(job, &id, input.enabled)?;
            Ok((
                Payload::Plugin {
                    plugin: json!(installed),
                    result: None,
                },
                true,
            ))
        }
        REMOVE => {
            let input: RemoveInput = parse(data)?;
            let id = plugin_id(&input.id)?;
            let removed = remove(job, &id)?;
            Ok((
                Payload::Result(json!({ "id": id.as_str(), "removed": removed })),
                removed,
            ))
        }
        TEST => {
            let input: IdInput = parse(data)?;
            let id = plugin_id(&input.id)?;
            Ok((Payload::Result(test(job, &id)?), false))
        }
        LOGS => {
            let input: IdInput = parse(data)?;
            let id = plugin_id(&input.id)?;
            Ok((
                Payload::Result(json!({ "id": id.as_str(), "lines": logs(job, &id)? })),
                false,
            ))
        }
        USAGE => {
            let input: UsageInput = parse(data)?;
            let id = input.id.as_deref().map(plugin_id).transpose()?;
            Ok((Payload::Result(usage(job, id.as_ref())?), false))
        }
        CONFIG => {
            let input: ConfigInput = parse(data)?;
            let id = plugin_id(&input.id)?;
            let view = config(job, &id, input.patch)?;
            Ok((Payload::Result(json!({ "config": view })), false))
        }
        other => Err(PageError::Malformed(format!(
            "unknown page post {other}"
        ))),
    }
}

/// `{ rid, op, ok, plugin | plugins | result | error }`, the same envelope the plugin panel uses.
fn reply(action: &str, data: &Value, outcome: Result<Payload, PageError>) -> Value {
    let rid = data.get("rid").cloned().unwrap_or(Value::Null);
    let op = action.strip_prefix("plugins.").unwrap_or(action).to_owned();
    let mut out = Map::new();
    out.insert("rid".to_owned(), rid);
    out.insert("op".to_owned(), Value::String(op));
    match outcome {
        Ok(payload) => {
            out.insert("ok".to_owned(), Value::Bool(true));
            match payload {
                Payload::Plugin { plugin, result } => {
                    out.insert("plugin".to_owned(), plugin);
                    if let Some(result) = result {
                        out.insert("result".to_owned(), result);
                    }
                }
                Payload::Plugins { plugins, result } => {
                    out.insert("plugins".to_owned(), plugins);
                    if let Some(result) = result {
                        out.insert("result".to_owned(), result);
                    }
                }
                Payload::Result(result) => {
                    out.insert("result".to_owned(), result);
                }
            }
        }
        Err(error) => {
            out.insert("ok".to_owned(), Value::Bool(false));
            out.insert("error".to_owned(), Value::String(error.to_string()));
        }
    }
    Value::Object(out)
}

/// The registry URL from settings, or the post's own; both are trimmed and the scheme is checked
/// by the registry reader.
fn registry_settings(job: &Job) -> Result<RegistrySettings, PageError> {
    let store = Store::open(&job.database)?;
    Ok(registry::registry_settings(&store)?)
}

fn require_registry_url(settings: &RegistrySettings) -> Result<String, PageError> {
    let url = settings.url.trim();
    if url.is_empty() {
        return Err(PageError::RegistryNotConfigured);
    }
    Ok(url.to_owned())
}

/// The folder a folder install may read: absolute, canonical, a directory, and outside the plugin
/// store (whose tree this module owns).
fn source_folder(
    job: &Job,
    store: &PluginStore,
    path: &str,
) -> Result<PathBuf, PageError> {
    let text = path.trim();
    if text.is_empty() {
        return Err(PageError::Rejected(
            "plugins.install.folder needs the folder path".into(),
        ));
    }
    if text.chars().count() > MAX_PATH_CHARS {
        return Err(PageError::Rejected(format!(
            "the plugin folder path is longer than {MAX_PATH_CHARS} characters"
        )));
    }
    let declared = Path::new(text);
    if !declared.is_absolute() {
        return Err(PageError::Rejected(format!(
            "the plugin folder {text} is not an absolute path"
        )));
    }
    let source = declared.canonicalize().map_err(|error| {
        PageError::Rejected(format!("the plugin folder {text} cannot be read: {error}"))
    })?;
    if !source.is_dir() {
        return Err(PageError::Rejected(format!(
            "the plugin folder {text} is not a directory"
        )));
    }
    if let Ok(root) = store.root().canonicalize()
        && source.starts_with(&root)
    {
        return Err(PageError::StoreFolder);
    }
    if let Ok(data_dir) = job.data_dir.canonicalize()
        && source == data_dir
    {
        return Err(PageError::StoreFolder);
    }
    Ok(source)
}

/// Reads and validates the manifest of a folder before the store copies anything.
fn read_manifest(folder: &Path) -> Result<Plugin, PageError> {
    let path = folder.join(Plugin::MANIFEST_FILE);
    let raw = fs::read(&path).map_err(|error| {
        PageError::Rejected(format!(
            "the plugin folder has no readable {}: {error}",
            Plugin::MANIFEST_FILE
        ))
    })?;
    let manifest: Plugin = serde_json::from_slice(&raw).map_err(|error| {
        PageError::Rejected(format!(
            "the plugin manifest {} is not valid JSON or has an unknown field: {error}",
            path.display()
        ))
    })?;
    manifest
        .validate_for_app(APP_VERSION)
        .map_err(|error| PageError::Rejected(format!("the plugin manifest is invalid: {error}")))?;
    Ok(manifest)
}

fn installed_view(installed: &InstalledPlugin) -> Installed {
    let manifest = &installed.manifest;
    Installed {
        id: manifest.id.as_str().to_owned(),
        name: manifest.name.clone(),
        version: manifest.version.clone(),
        kind: manifest.kind.as_str().to_owned(),
        description: manifest.description.clone(),
        enabled: installed.enabled,
        signed: installed.signed,
        digest: installed.digest.clone(),
        installed_at: installed.installed_at,
        dir: installed.dir.to_string_lossy().into_owned(),
        tools: manifest.tools.len(),
        prompts: manifest.prompts.len(),
        hooks: manifest.hooks.len(),
        settings: manifest.settings.len(),
        services: manifest.services.len(),
        setting_fields: manifest.settings.clone(),
        prompt_entries: manifest.prompts.clone(),
        server: manifest.server.is_some(),
        capabilities: manifest.capabilities.clone(),
        surfaces: manifest.surfaces.clone(),
        panel: manifest.panel.as_ref().map(|panel| PanelSummary {
            title: panel.title.clone(),
            icon: panel.icon.as_str().to_owned(),
            tone: panel.tone.as_str().to_owned(),
            icon_file: panel.icon_file.clone(),
        }),
        settings_page: manifest.settings_page.clone(),
        update: manifest.update.clone(),
        checksum: manifest.checksum.clone(),
        min_app_version: manifest.min_app_version.clone(),
        default_enabled: manifest.default_enabled,
    }
}

/// `candidate` is a newer version than `current`, by semver.
fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(candidate), Some(current)) => candidate > current,
        _ => candidate != current,
    }
}

/// The newest version of one index entry, by semver. The registry resolves `None` the same way;
/// this one only decides whether an update exists and which exact version to install.
fn newest_version(
    plugin: &registry::RegistryPlugin,
) -> Result<&registry::RegistryVersion, PageError> {
    plugin
        .versions
        .iter()
        .max_by(
            |left, right| match (parse_version(&left.version), parse_version(&right.version)) {
                (Some(left), Some(right)) => left.cmp(&right),
                _ => left.version.cmp(&right.version),
            },
        )
        .ok_or_else(|| {
            PageError::Registry(RegistryError::NoVersions {
                id: plugin.id.to_string(),
            })
        })
}

/// The search filter: id, name or description containing the needle (already lowercased).
fn matches(plugin: &registry::RegistryPlugin, needle: &str) -> bool {
    plugin.id.as_str().to_lowercase().contains(needle)
        || plugin.name.to_lowercase().contains(needle)
        || plugin
            .description
            .as_deref()
            .is_some_and(|description| description.to_lowercase().contains(needle))
}

fn parse<T: for<'de> Deserialize<'de>>(data: &Value) -> Result<T, PageError> {
    serde_json::from_value(data.clone()).map_err(|error| PageError::Malformed(error.to_string()))
}

fn plugin_id(text: &str) -> Result<PluginId, PageError> {
    PluginId::new(text.trim()).map_err(|error| PageError::Malformed(error.to_string()))
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ListInput {
    #[serde(default, rename = "rid")]
    _rid: Value,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InstallFolderInput {
    #[serde(default, rename = "rid")]
    _rid: Value,
    path: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SearchInput {
    #[serde(default, rename = "rid")]
    _rid: Value,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    query: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InstallRegistryInput {
    #[serde(default, rename = "rid")]
    _rid: Value,
    id: String,
    #[serde(default)]
    version: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UpdateInput {
    #[serde(default, rename = "rid")]
    _rid: Value,
    id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EnableInput {
    #[serde(default, rename = "rid")]
    _rid: Value,
    id: String,
    enabled: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RemoveInput {
    #[serde(default, rename = "rid")]
    _rid: Value,
    id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct IdInput {
    #[serde(default, rename = "rid")]
    _rid: Value,
    id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UsageInput {
    #[serde(default, rename = "rid")]
    _rid: Value,
    #[serde(default)]
    id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConfigInput {
    #[serde(default, rename = "rid")]
    _rid: Value,
    id: String,
    #[serde(default)]
    patch: Option<Value>,
}
