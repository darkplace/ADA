//! The plugin engine, phases P0–P3: the manifest (`ada_domain::Plugin`), the store, the
//! per-plugin configuration, the signed registry and the process supervisor.
//!
//! * [`store`] owns `<dataDir>/plugins`: one folder per plugin, the `plugins.json` lock, the
//!   deterministic digest, the atomic install, the private `data/` and enable/disable/remove.
//! * [`config`] owns the non-secret settings row `plugin.config.<id>` and the keyring slots
//!   `plugin.<id>.<field>`, and validates a save against the manifest's typed settings.
//! * [`registry`] owns the signed index: `RegistryIndex` and its cotas, the `index.pem` beside the
//!   index or the `pluginTrustedKey` in Settings, the Ed25519 signature over
//!   `<id>@<version>:<sha256>`, the 100 MiB download cap, the two-pass tar.gz extraction and the
//!   install that ends in [`store::PluginStore::install`] with `signed: true`.
//! * [`runtime`] owns the process: one MCP server per enabled plugin, launched lazily through
//!   `setsid`, with the allowlisted environment of the legacy, the keyring secrets the grant
//!   allows, the [`mcp_client::Client`](crate::mcp_client::Client) handshake, the redacted
//!   stderr ring and the CPU/RSS of the tree from the portable process probe.
//! * [`turn`] owns the tools one turn offers: `plugin__<id>__<tool>`, the raw `inputSchema`, the
//!   plan of callable names and the body an `isError` result turns into.
//! * [`panel`] owns what a plugin's own WebView panel asks for (phase P5): the contained HTML and
//!   its CSP and `baseUrl`, the `data/` file bridge and its limits, configuration and secrets, the
//!   context, the i18n bundle, a tool through the supervisor and the two open actions, plus the
//!   `plugins` list the snapshot carries and the event sent when it changes.
//! * [`page`] owns the Plugins page posts (phase P6): list, install from a folder, search and
//!   install from the registry, update, enable/disable, remove, the handshake test, the redacted
//!   logs, the process usage and the configuration, all on worker threads and answered with
//!   `plugins.reply`.
//! * [`server`] owns the local settings server of a plugin (phase P7a): one `setsid` process with
//!   the allowlisted environment plus `PORT` and the 16-byte token, the poll for
//!   `data/server.json` with path containment and a 10 s deadline, the tokenised `127.0.0.1` URL
//!   with `root`, and the typed `plugins.server.start|stop|status` posts.
//! * [`vnc`] owns the VNC bridge of a panel (phase P7c): a loopback WebSocket on an ephemeral port
//!   whose handshake demands a 16-byte token, one thread per connection piping binary messages to
//!   `127.0.0.1:<port>` (`1024..=65535`), and the start/stop behind `plugin.panel.vnc.*`.
//! * [`services`] owns the `services` a manifest declares (phase P7c): process services matched
//!   against the portable process table (Linux `/proc`, macOS native/`ps`, Windows native APIs)
//!   by name and command line, and Docker container or compose project services queried with the
//!   read-only CLI where declared.
//! * [`updates`] owns the GitHub release feed (phase P8): the channel from `updateChannel`, the
//!   releases and the asset with its `{version}` template, the SHA-256 from `asset.digest` or a
//!   checksums file, the registry's safe tar.gz extraction, the id check and the install with
//!   `signed: false` (the GitHub path is not signed, by design).
//!
//! Not here yet (later phases of the plugin engine): the settings window itself (the
//! host returns the URL and the UI opens it in its Browser panel), the VNC client a panel would
//! need to draw the session, a Docker query for `container`/`composeProject` services, and the
//! invented UI. `nsh` registers the panel, page and server posts; nothing here renders. Every
//! registry, runtime, page, panel and server call is blocking (network, disk, a child process): the
//! caller runs it on a worker thread.

pub mod config;
pub(crate) mod command;
pub mod extensions;
pub mod page;
pub mod panel;
pub mod registry;
pub mod runtime;
pub mod server;
pub mod services;
pub mod store;
pub mod trace;
pub mod turn;
pub mod updates;
pub mod vnc;

use std::path::Path;
use std::sync::Arc;

use ada_store::{Keyring, KeyringError};

pub use config::{
    CONFIG_PREFIX, ConfigPatch, MAX_DISABLED_PROMPTS, MAX_TEXT_CHARS, PluginConfig,
    PluginConfigError, PluginConfigView, SecretState, config_key, config_view, read_config,
    read_secret, save_config, save_secret, secret_account, write_config,
};
pub use panel::{
    CSP, MAX_DATA_FILES, MAX_DATA_READ, MAX_DATA_WRITE, MAX_HTML, PanelContent, PanelError,
    PanelSummary, Summary,
};
pub use page::{Installed, PageError, SearchEntry};
pub use registry::{
    KEY_FILE, MAX_ARTIFACT_BYTES, MIN_SIGNATURE, RegistryError, RegistryIndex, RegistryPlugin,
    RegistrySettings, RegistryVersion, install_from_registry, is_registry_url, registry_index,
    registry_key, registry_settings, signature_payload,
};
pub use runtime::{
    CONTROL_TIMEOUT, ConfigSource, Deps, HANDSHAKE_TIMEOUT, Host, LOG_LINES, LOG_LINE_CHARS, MASK,
    MIN_SECRET_CHARS, MemoryConfig, ProcessUsage, Redactor, RuntimeError, STOP_GRACE, Status,
    StoreConfig, Supervisor, TOOL_TIMEOUT, config_json, plugin_env, resolve_command,
};
pub use server::{ServerError, Servers};
pub use services::{DockerRunner, ServiceUsage, Services};
pub use store::{
    DATA_DIR, InstallOptions, InstalledPlugin, MANIFEST_FILE, MAX_DIGEST_FILES,
    PluginStore, PluginStoreError, digest_folder, now_ms,
};
pub use vnc::{Vnc, VncError};
pub use turn::{TurnPlugins, tool_name};
pub use updates::{
    Asset, Channel, Check, CheckStatus, Fetch, HttpFetch, Outcome, Release, UpdateError,
    update_channel,
};

/// The supervisor the app host uses: `<dataDir>/plugins` for the store, the app database for the
/// non-secret `plugin.config.<id>` settings, the keyring for the secrets, the process environment
/// for the allowlisted variables and the interface language. A database that cannot be opened a
/// second time leaves the settings at their defaults instead of disabling the plugins: the plugin
/// store is a different file.
pub fn supervisor(
    data_dir: &Path,
    database: &Path,
    keyring: Result<Arc<dyn Keyring>, KeyringError>,
    language: &str,
) -> Result<Supervisor, RuntimeError> {
    let config: Arc<dyn ConfigSource> = match StoreConfig::open(database) {
        Ok(config) => Arc::new(config),
        Err(error) => {
            eprintln!("ADA: plugin settings are at their defaults ({error})");
            Arc::new(MemoryConfig::default())
        }
    };
    let mut deps = Deps::new(data_dir)
        .with_config(config)
        .with_host(Host::current())
        .with_language(language);
    if let Ok(keyring) = keyring {
        deps = deps.with_keyring(keyring);
    }
    Supervisor::new(deps)
}


/// Folder under the data directory that holds every installed plugin.
pub const DIR: &str = "plugins";
/// Lock file name inside [`DIR`].
pub const LOCK_FILE: &str = "plugins.json";
/// Lock schema version.
pub const LOCK_VERSION: u32 = 1;

/// The version this binary reports. A manifest asking for more is refused on install.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");








