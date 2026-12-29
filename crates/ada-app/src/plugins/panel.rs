//! The panel API (phase P5): what a plugin's own WebView panel asks the host for, and what the rail
//! needs to show it. The UI itself is another branch; this module is the contract it calls.
//!
//! Nine posts, all answered with the `plugin.panel.reply` host event keyed by the `rid` the post
//! carried (the same shape as [`crate::sessions`]): `{ rid, op, ok, data | error }`, where `op` is
//! the suffix of the post (`content`, `data`, `config`, `context`, `tool`, `messages`, `open`,
//! `vnc.start`, `vnc.stop`).
//!
//! ```text
//! plugin.panel.content  { pluginId, view? }                    -> { title, html, entry, baseUrl, csp, truncated, bytes }
//! plugin.panel.data     { pluginId, op, path?, data? }          -> list { files, count, truncated } | read { path, text, bytes } | write { path, bytes }
//! plugin.panel.config   { pluginId, patch? }                    -> { config }
//! plugin.panel.context  { pluginId, projectId?, taskId? }       -> { pluginId, language, projectId?, taskId?, projectRoot? }
//! plugin.panel.tool     { pluginId, tool, args }                -> the same body a turn's plugin call returns
//! plugin.panel.messages { pluginId, language }                  -> { language, default, dict, messages }
//! plugin.panel.open     { pluginId?, kind, target }             -> { kind, target }
//! plugin.panel.vnc.start { pluginId, port }                     -> { url, port }
//! plugin.panel.vnc.stop  { pluginId }                           -> { stopped }
//! ```
//!
//! The VNC posts (phase P7c) are the panel half of [`super::vnc`]: the plugin must be installed and
//! enabled, the port is validated (`1024..=65535`; `0` is refused), and the answer is the loopback
//! WebSocket URL the panel dials. The token lives only inside that URL; the reply is never logged.
//!
//! Nothing here accepts a path from the client to find the *plugin*: the `pluginId` names it and
//! the host resolves `<dataDir>/plugins/<id>` from the store, as the legacy protocol did (it never
//! read a path out of the URL either). The only client paths are inside a folder that is already
//! bounded: the plugin's `data/` (contained, `..` and absolute paths refused) and, for
//! `openFolder`, the roots the shell hands in.
//!
//! HTML: the `entry` (or the same entry with `?view=settings` when the post asks for
//! `view: "settings"`) is resolved inside the installed folder, canonicalized and required to stay
//! inside it; a symlink that escapes the folder is refused. At most [`MAX_HTML`] bytes are served
//! (the legacy `slice(0, 6_000_000)`), and `truncated` says when the file was longer, because a
//! cut document is a broken panel and the host must not pretend otherwise.
//!
//! `baseUrl`: NSH 0.9 refuses a `file://` base for inline HTML (`ERR_ACCESS_DENIED`; only
//! `http`/`https` are allowed by its webview access check), so the panel is served with its local
//! relative assets inlined. Every local reference in the HTML (script `src`, stylesheet `link`
//! `href`, image/source/audio/video `src`, and `url(...)` inside inline or linked CSS) is resolved
//! inside the installed folder and replaced by its bytes: scripts and styles become inline
//! elements (the CSP allows `'unsafe-inline'`, not `data:` for script/style), while images, fonts
//! and media become `data:` URIs. References that leave the plugin folder (absolute paths, `..`,
//! a symlink pointing outside), are missing, or point at a remote URL are left untouched. The
//! whole served HTML stays under [`MAX_HTML`]: an inline replacement that would exceed the cap is
//! skipped and `truncated` is set, so the limit is always declared. Because nothing local is
//! loaded through a base URL anymore, `baseUrl` is the empty string.
//!
//! CSP: [`CSP`] is the legacy `panel-protocol.ts` policy verbatim. It is declared here and returned
//! with the content, so the WebView/HTTP layer that serves the HTML applies the same document
//! policy; a panel runs its own inline script and nothing else.
//!
//! `data/` limits, from `src/main/plugins/manager.ts:534-592`: at most [`MAX_DATA_FILES`] files are
//! listed, a read is at most [`MAX_DATA_READ`] bytes of UTF-8, a write is at most
//! [`MAX_DATA_WRITE`] bytes and lands `0600` in a `0700` folder. Unlike the legacy, a symlink is
//! never followed out of `data/`: `dataPath` there was lexical, so a symlink planted inside the
//! folder could read or overwrite anything the user can.
//!
//! `plugin.panel.config` reads and saves the same configuration P1 owns (settings row plus keyring
//! secrets) and, on a successful save, closes the plugin's runtime so the next launch reads the new
//! values, exactly like the supervisor's `config_saved`; it stops the plugin's settings server and
//! its VNC bridge too, so the next open reads the same values and dials a fresh bridge. The
//! database is opened by this module on the worker thread (`<dataDir>/ada.db`), never shared
//! with the shell's connection.
//!
//! `plugin.panel.tool` runs one tool through the P3 supervisor and returns what
//! [`crate::plugins::turn`] returns to a turn. The gate of P4 (the approval card) is the *turn's*:
//! a panel call is the person pressing a button in the plugin's own UI, which is what the legacy
//! did, so it asks nothing. What it does enforce is the plugin's own listing: only an enabled MCP
//! plugin, started through the supervisor, and only a tool name its live `tools/list` named.
//!
//! `plugin.panel.messages` loads the manifest's i18n bundle from the plugin folder (each file
//! contained and capped at [`MAX_LOCALE_BYTES`]) and returns the dictionary for the requested
//! language with the bundle's default as fallback, as the legacy frame picked it.
//!
//! Snapshot: [`summaries`] is the `plugins` list the snapshot carries and the rail reads
//! (`id, name, version, kind, description, enabled, signed, panel, settingsPage, tools, prompts`).
//! [`EVENT`] is the host event the shell sends when that list changes.
//!
//! Blocking: `content`, `data`, `config`, `messages` and `tool` touch disk or a child process.
//! [`handle`] runs each on its own thread; the shell never calls them from the event thread.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::thread;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use ada_domain::{PluginId, PluginKind, PluginSettingsPage};
use ada_store::{Keyring, Store};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::config::{ConfigPatch, PluginConfigError, PluginConfigView, config_view, save_config};
use super::runtime::{RuntimeError, Supervisor, TOOL_TIMEOUT};
use super::store::{PluginStore, PluginStoreError, now_ms};

/// The posts the views send.
pub const CONTENT: &str = "plugin.panel.content";
pub const DATA: &str = "plugin.panel.data";
pub const CONFIG: &str = "plugin.panel.config";
pub const CONTEXT: &str = "plugin.panel.context";
pub const TOOL: &str = "plugin.panel.tool";
pub const MESSAGES: &str = "plugin.panel.messages";
pub const OPEN: &str = "plugin.panel.open";
pub const VNC_START: &str = "plugin.panel.vnc.start";
pub const VNC_STOP: &str = "plugin.panel.vnc.stop";
pub const EXPORT_PDF: &str = "plugin.panel.exportPdf";
/// The one host event every post is answered with.
pub const REPLY: &str = "plugin.panel.reply";
/// The host event the shell sends when the installed-plugin list changed (legacy push `plugins`).
pub const EVENT: &str = "plugins";

/// Every post, for the registration in the NSH host.
pub const COMMANDS: [&str; 10] = [
    CONTENT, DATA, CONFIG, CONTEXT, TOOL, MESSAGES, OPEN, VNC_START, VNC_STOP, EXPORT_PDF,
];

/// The most HTML bytes served for one panel (legacy `slice(0, 6_000_000)`).
pub const MAX_HTML: usize = 6_000_000;
/// The most files `listData` returns (legacy `:534-560`).
pub const MAX_DATA_FILES: usize = 500;
/// The most bytes `readData` returns (legacy 8 MiB).
pub const MAX_DATA_READ: u64 = 8 * 1024 * 1024;
/// The most bytes `writeData` accepts (legacy 2 MiB).
pub const MAX_DATA_WRITE: usize = 2 * 1024 * 1024;
/// One locale file longer than this is skipped (legacy `pluginI18n`, `store.ts:75-99`).
pub const MAX_LOCALE_BYTES: u64 = 2_000_000;
/// Locale files loaded for one bundle. The manifest bounds each entry, not the count.
pub const MAX_LOCALES: usize = 64;

/// The legacy `panel-protocol.ts` policy: a panel runs its own inline script and loads no network.
pub const CSP: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; \
img-src data:; font-src data:; connect-src 'self' ws://127.0.0.1:* http://127.0.0.1:*; \
frame-ancestors 'self' file: rea-harness-panel:";

/// How a worker thread hands a host event back to the shell.
pub type Emit = Arc<dyn Fn(&'static str, Value) + Send + Sync>;

/// Why a panel request did not produce an answer. `Display` is the text the panel reads.
#[derive(Debug, thiserror::Error)]
pub enum PanelError {
    #[error("plugin {id} is not installed")]
    NotInstalled { id: String },
    #[error("plugin {id} is disabled")]
    Disabled { id: String },
    #[error("plugin {name} declares no panel")]
    NoPanel { name: String },
    #[error("the panels are read with view \"settings\" or none; {view:?} is not served")]
    UnknownView { view: String },
    #[error("the panel entry {path} escapes the installed folder")]
    EntryOutside { path: String },
    #[error("the panel entry {path} is missing or is not a regular file")]
    EntryMissing { path: String },
    #[error("plugin data path {path:?} is outside the plugin's data folder")]
    DataOutside { path: String },
    #[error("plugin data path {path:?} is missing")]
    DataMissing { path: String },
    #[error("plugin data file {path:?} is larger than {max} bytes")]
    DataTooLarge { path: String, max: u64 },
    #[error("unknown data operation {op:?}; expected list, read or write")]
    UnknownDataOp { op: String },
    #[error("malformed request: {0}")]
    Malformed(String),
    #[error("plugin {id} is not an MCP plugin, so it has no tools")]
    NotMcp { id: String },
    #[error("plugin {name} does not list the tool {tool:?}")]
    UnknownTool { name: String, tool: String },
    #[error("{0}")]
    ToolFailed(String),
    #[error("the plugin runtime is not available")]
    NoRuntime,
    #[error("the VNC bridge is not available")]
    NoVnc,
    #[error("{0}")]
    Rejected(String),
    #[error(transparent)]
    Config(#[from] PluginConfigError),
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    #[error(transparent)]
    Vnc(#[from] super::vnc::VncError),
    #[error(transparent)]
    Store(#[from] PluginStoreError),
    #[error(transparent)]
    Database(#[from] ada_store::StoreError),
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// The HTML of one panel, ready for the WebView.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelContent {
    pub plugin_id: String,
    pub title: String,
    /// The manifest's relative entry, for the host to display and compose navigation.
    pub entry: String,
    pub html: String,
    /// Always empty: NSH rejects `file://` bases, so local assets are inlined instead.
    pub base_url: String,
    pub csp: &'static str,
    /// `"settings"` when the post asked for the plugin's own settings page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub view: Option<String>,
    /// The served HTML hit [`MAX_HTML`]: the entry was longer and was cut, or an inline asset was
    /// skipped because inlining it would have exceeded the cap. See the module docs.
    pub truncated: bool,
    pub bytes: usize,
}

/// One installed plugin as the snapshot and the rail show it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub id: String,
    pub name: String,
    pub version: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub enabled: bool,
    pub signed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub panel: Option<PanelSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings_page: Option<PluginSettingsPage>,
    /// How many tools the manifest declares (metadata; a live `tools/list` can differ).
    pub tools: usize,
    /// How many prompt-pack entries the manifest carries.
    pub prompts: usize,
    /// Prompt-pack entries declared by this plugin (`promptPacks` in `snapshot.plugins`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prompt_packs: Vec<Value>,
    /// Lifecycle hooks declared by this plugin (`hooks` in `snapshot.plugins`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hooks: Vec<Value>,
    /// Provider adapters declared by `PluginKind::Provider` (`providerAdapters` in `snapshot.plugins`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub provider_adapters: Vec<Value>,
    /// Specialist mounts declared via `PluginSurface::Specialist` (`specialistMounts` in `snapshot.plugins`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub specialist_mounts: Vec<Value>,
}

/// The rail part of a panel plugin.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelSummary {
    pub title: String,
    pub icon: String,
    pub tone: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_file: Option<String>,
}

/// The i18n bundle of one plugin: the dictionary for the asked language plus every locale.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Messages {
    pub language: String,
    pub default: String,
    /// `messages[language]`, falling back to `messages[default]`; `{}` when neither exists.
    pub dict: serde_json::Map<String, Value>,
    /// Every locale the plugin ships, flat `key: text` maps.
    pub messages: serde_json::Map<String, Value>,
}

/// What one panel job may reach. Built by the shell from its own data, cheap to clone, and safe to
/// move to a worker thread: the supervisor and the keyring are shared handles.
#[derive(Clone)]
pub struct Job {
    /// `<dataDir>`; the store lives in `<dataDir>/plugins`.
    pub data_dir: PathBuf,
    /// `<dataDir>/ada.db`, opened by the job for the configuration posts.
    pub database: PathBuf,
    pub keyring: Option<Arc<dyn Keyring>>,
    pub supervisor: Option<Arc<Supervisor>>,
    /// The settings servers; a configuration save stops the plugin's own one.
    pub servers: Option<Arc<super::server::Servers>>,
    /// The VNC bridges (phase P7c): `plugin.panel.vnc.start|stop` open and close one per plugin.
    pub vnc: Option<Arc<super::vnc::Vnc>>,
    /// The interface language a panel sees in its `context`.
    pub language: String,
    /// The project folders `context` resolves and `openFolder` may reveal.
    pub projects: Vec<(String, PathBuf)>,
    /// Extra folders `openFolder` may reveal (the app's downloads).
    pub roots: Vec<PathBuf>,
}

impl Job {
    /// A job with nothing but a data directory; a test or a caller that only serves HTML.
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        let data_dir = data_dir.into();
        Self {
            database: data_dir.join("ada.db"),
            data_dir,
            keyring: None,
            supervisor: None,
            servers: None,
            vnc: None,
            language: "en".into(),
            projects: Vec::new(),
            roots: Vec::new(),
        }
    }

    fn project_root(&self, id: &str) -> Option<PathBuf> {
        self.projects
            .iter()
            .find(|(project, _)| project == id)
            .map(|(_, folder)| folder.clone())
    }
}

/// The installed plugins as the snapshot's `plugins` list carries them, ordered like the store.
pub fn summaries(store: &PluginStore) -> Result<Vec<Summary>, PluginStoreError> {
    Ok(store.list()?.iter().map(summary_of).collect())
}

fn summary_of(installed: &super::store::InstalledPlugin) -> Summary {
    let manifest = &installed.manifest;
    let prompt_packs: Vec<Value> = manifest
        .prompts
        .iter()
        .map(|entry| {
            json!({
                "id": format!("{}:{}", manifest.id.as_str(), entry.file),
                "file": entry.file,
                "kind": entry.kind.as_str(),
                "name": entry.name.clone().unwrap_or_else(|| entry.file.trim_end_matches(".md").to_owned()),
                "goal": entry.goal,
                "targetKind": entry.target,
                "description": entry.description,
                "enabled": installed.enabled,
            })
        })
        .collect();
    let hooks: Vec<Value> = manifest
        .hooks
        .iter()
        .enumerate()
        .map(|(i, h)| {
            let phase = if h.event.as_str().ends_with(".before") || h.event.as_str() == "task.start" {
                "before"
            } else {
                "after"
            };
            json!({
                "id": format!("{}:hook:{i}", manifest.id.as_str()),
                "event": h.event.as_str(),
                "phase": phase,
                "command": h.command,
                "blocking": h.blocking,
                "timeoutMs": h.timeout_ms,
            })
        })
        .collect();
    let provider_adapters: Vec<Value> = if manifest.kind == ada_domain::PluginKind::Provider {
        manifest
            .provider
            .as_ref()
            .map(|p| {
                vec![json!({
                    "pluginId": manifest.id.as_str(),
                    "id": format!("plugin:{}", manifest.id.as_str()),
                    "label": p.label,
                    "baseUrl": p.base_url,
                    "models": p.models,
                    "model": p.models.first().cloned(),
                })]
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let specialist_mounts: Vec<Value> = if manifest.surfaces.contains(&ada_domain::PluginSurface::Specialist) {
        vec![json!({
            "id": manifest.id.as_str(),
            "label": manifest.name,
            "path": installed.dir.display().to_string(),
            "description": manifest.description,
        })]
    } else {
        Vec::new()
    };
    Summary {
        id: manifest.id.as_str().to_owned(),
        name: manifest.name.clone(),
        version: manifest.version.clone(),
        kind: manifest.kind.as_str().to_owned(),
        description: manifest.description.clone(),
        enabled: installed.enabled,
        signed: installed.signed,
        panel: manifest.panel.as_ref().map(|panel| PanelSummary {
            title: panel.title.clone(),
            icon: panel.icon.as_str().to_owned(),
            tone: panel.tone.as_str().to_owned(),
            icon_file: panel.icon_file.clone(),
        }),
        settings_page: manifest.settings_page.clone(),
        tools: manifest.tools.len(),
        prompts: manifest.prompts.len(),
        prompt_packs,
        hooks,
        provider_adapters,
        specialist_mounts,
    }
}

/// The HTML of one panel (`panelContent`). `view` is `None` or `"settings"`; anything else is
/// refused rather than silently treated as the normal view.
pub fn content(
    store: &PluginStore,
    id: &PluginId,
    view: Option<&str>,
) -> Result<PanelContent, PanelError> {
    if let Some(view) = view.filter(|view| *view != "settings") {
        return Err(PanelError::UnknownView {
            view: view.to_owned(),
        });
    }
    let installed = store.get(id)?.ok_or_else(|| PanelError::NotInstalled {
        id: id.as_str().to_owned(),
    })?;
    if !installed.enabled {
        return Err(PanelError::Disabled {
            id: id.as_str().to_owned(),
        });
    }
    let panel = installed
        .manifest
        .panel
        .as_ref()
        .ok_or_else(|| PanelError::NoPanel {
            name: installed.manifest.name.clone(),
        })?;
    let folder = installed.dir.canonicalize().map_err(|_| PanelError::EntryMissing {
        path: panel.entry.clone(),
    })?;
    // The manifest validation already refused `..` and absolute entries; the canonicalized path is
    // what proves the file that is actually read stays inside the folder (a symlink may not).
    let resolved = folder
        .join(&panel.entry)
        .canonicalize()
        .map_err(|_| PanelError::EntryMissing {
            path: panel.entry.clone(),
        })?;
    if !resolved.starts_with(&folder) {
        return Err(PanelError::EntryOutside {
            path: panel.entry.clone(),
        });
    }
    if !resolved.is_file() {
        return Err(PanelError::EntryMissing {
            path: panel.entry.clone(),
        });
    }
    let (html, mut truncated) = read_capped(&resolved, MAX_HTML)?;
    let (html, capped) = inline_panel_html(&html, &folder);
    if capped {
        truncated = true;
    }
    Ok(PanelContent {
        plugin_id: id.as_str().to_owned(),
        title: panel.title.clone(),
        entry: panel.entry.clone(),
        bytes: html.len(),
        html,
        base_url: String::new(),
        csp: CSP,
        view: view.map(str::to_owned),
        truncated,
    })
}

/// Reads at most `max` bytes; the flag says the file was longer.
fn read_capped(path: &Path, max: usize) -> Result<(String, bool), PanelError> {
    let file = fs::File::open(path)?;
    let length = file.metadata()?.len();
    let mut bytes = Vec::with_capacity(usize::try_from(length.min(max as u64)).unwrap_or(0));
    file.take(max as u64).read_to_end(&mut bytes)?;
    Ok((
        String::from_utf8_lossy(&bytes).into_owned(),
        length > max as u64,
    ))
}

struct Inliner<'a> {
    folder: &'a Path,
    projected: usize,
    cap: usize,
    truncated: bool,
}

impl<'a> Inliner<'a> {
    fn fits(&self, original: usize, replacement: usize) -> bool {
        self.projected
            .checked_sub(original)
            .and_then(|base| base.checked_add(replacement))
            .is_some_and(|total| total <= self.cap)
    }

    fn apply(&mut self, original: usize, replacement: usize) {
        self.projected = self.projected - original + replacement;
    }
}

/// Inlines the panel's local relative assets into its HTML (see the module docs). The bool says
/// the [`MAX_HTML`] cap forced a replacement to be skipped.
fn inline_panel_html(html: &str, folder: &Path) -> (String, bool) {
    let mut inliner = Inliner {
        folder,
        projected: html.len(),
        cap: MAX_HTML,
        truncated: false,
    };
    let out = inliner.rewrite(html);
    (out, inliner.truncated)
}

impl<'a> Inliner<'a> {
    fn local_text(&self, base: &Path, reference: &str) -> Option<(PathBuf, String)> {
        let path = resolve_local(self.folder, base, reference)?;
        let bytes = read_local_file(&path)?;
        Some((path, String::from_utf8_lossy(&bytes).into_owned()))
    }

    fn rewrite(&mut self, html: &str) -> String {
        let bytes = html.as_bytes();
        let mut out = String::with_capacity(html.len().min(self.cap));
        let mut i = 0;
        while i < bytes.len() {
            let Some(rel) = html[i..].find('<') else {
                out.push_str(&html[i..]);
                break;
            };
            let lt = i + rel;
            if lt > i {
                out.push_str(&html[i..lt]);
            }
            i = lt;
            if html[i..].starts_with("<!--") {
                let end = html[i + 4..]
                    .find("-->")
                    .map(|p| (i + 4 + p + 3).min(bytes.len()))
                    .unwrap_or(bytes.len());
                out.push_str(&html[i..end]);
                i = end;
                continue;
            }
            if html[i..].starts_with("<!") || html[i..].starts_with("<?") || html[i..].starts_with("</") {
                if let Some(gt) = html[i..].find('>') {
                    let end = i + gt + 1;
                    out.push_str(&html[i..end]);
                    i = end;
                } else {
                    out.push_str(&html[i..]);
                    break;
                }
                continue;
            }
            let Some(gt) = tag_end(html, i) else {
                out.push_str(&html[i..]);
                break;
            };
            let tag_raw = &html[i..=gt];
            let Some(parsed) = parse_tag(tag_raw) else {
                out.push_str(tag_raw);
                i = gt + 1;
                continue;
            };
            let name = parsed.name.as_str();
            if name == "script" {
                let Some((_content_start, close_start, close_end)) =
                    find_close_tag(html, gt + 1, "script")
                else {
                    out.push_str(&html[i..]);
                    break;
                };
                let original = &html[i..close_end];
                let mut inlined = None;
                if let Some(src_attr) = parsed.attrs.iter().find(|attr| attr.name == "src")
                    && let Some((vs, ve)) = src_attr.value
                    && let Some((_path, text)) =
                        self.local_text(self.folder, &tag_raw[vs..ve])
                {
                    let open = remove_attr(tag_raw, src_attr);
                    let close = &html[close_start..close_end];
                    let candidate = format!("{open}{}{close}", escape_raw_close(&text, "script"));
                    if self.fits(original.len(), candidate.len()) {
                        inlined = Some(candidate);
                    } else {
                        self.truncated = true;
                    }
                }
                if let Some(candidate) = inlined {
                    self.apply(original.len(), candidate.len());
                    out.push_str(&candidate);
                } else {
                    out.push_str(original);
                }
                i = close_end;
                continue;
            }
            if name == "style" {
                let Some((_content_start, close_start, close_end)) =
                    find_close_tag(html, gt + 1, "style")
                else {
                    out.push_str(&html[i..]);
                    break;
                };
                let content = &html[gt + 1..close_start];
                let max_len = self
                    .cap
                    .saturating_sub(self.projected)
                    .saturating_add(content.len());
                let mut capped = false;
                let css = inline_css(content, self.folder, self.folder, max_len, &mut capped);
                let escaped = escape_raw_close(&css, "style");
                out.push_str(tag_raw);
                if self.fits(content.len(), escaped.len()) {
                    self.apply(content.len(), escaped.len());
                    out.push_str(&escaped);
                } else {
                    self.truncated = true;
                    out.push_str(content);
                }
                out.push_str(&html[close_start..close_end]);
                if capped {
                    self.truncated = true;
                }
                i = close_end;
                continue;
            }
            if name == "link"
                && let Some(rel) = attr_value(tag_raw, &parsed, "rel")
                && rel
                    .split_ascii_whitespace()
                    .any(|token| token.eq_ignore_ascii_case("stylesheet"))
                && let Some(href) = attr_value(tag_raw, &parsed, "href")
                && let Some((path, css_text)) = self.local_text(self.folder, href)
            {
                let media = attr_value(tag_raw, &parsed, "media").map(escape_attr);
                let open = match media {
                    Some(media) => format!("<style media=\"{media}\">"),
                    None => "<style>".to_owned(),
                };
                let close = "</style>";
                let base_budget = self
                    .cap
                    .saturating_sub(self.projected)
                    .saturating_add(tag_raw.len());
                let wrapper = open.len() + close.len();
                let mut candidate = None;
                if base_budget > wrapper {
                    let max_len = base_budget - wrapper;
                    let base = path.parent().unwrap_or(self.folder);
                    let mut capped = false;
                    let css = inline_css(&css_text, self.folder, base, max_len, &mut capped);
                    let style = format!("{open}{}{close}", escape_raw_close(&css, "style"));
                    if self.fits(tag_raw.len(), style.len()) {
                        candidate = Some(style);
                    } else {
                        self.truncated = true;
                    }
                    if capped {
                        self.truncated = true;
                    }
                } else {
                    self.truncated = true;
                }
                match candidate {
                    Some(style) => {
                        self.apply(tag_raw.len(), style.len());
                        out.push_str(&style);
                    }
                    None => out.push_str(tag_raw),
                }
                i = gt + 1;
                continue;
            }
            let mut replacements: Vec<(usize, usize, String)> = Vec::new();
            for attr in &parsed.attrs {
                let Some((vs, ve)) = attr.value else {
                    continue;
                };
                let value = &tag_raw[vs..ve];
                if attr.name == "src"
                    && matches!(name, "img" | "source" | "audio" | "video")
                {
                    if let Some(uri) = local_data_uri(self.folder, self.folder, value) {
                        replacements.push((vs, ve, uri));
                    }
                } else if attr.name == "style" {
                    let max_len = self
                        .cap
                        .saturating_sub(self.projected)
                        .saturating_add(value.len());
                    let mut capped = false;
                    let css = inline_css(value, self.folder, self.folder, max_len, &mut capped);
                    if capped {
                        self.truncated = true;
                    }
                    if css != value {
                        replacements.push((vs, ve, css));
                    }
                }
            }
            if replacements.is_empty() {
                out.push_str(tag_raw);
            } else {
                let new_tag = apply_replacements(tag_raw, replacements);
                if self.fits(tag_raw.len(), new_tag.len()) {
                    self.apply(tag_raw.len(), new_tag.len());
                    out.push_str(&new_tag);
                } else {
                    self.truncated = true;
                    out.push_str(tag_raw);
                }
            }
            i = gt + 1;
        }
        out
    }
}

struct ParsedTag {
    name: String,
    attrs: Vec<TagAttr>,
}

struct TagAttr {
    name: String,
    lead_start: usize,
    end: usize,
    value: Option<(usize, usize)>,
}

fn parse_tag(tag: &str) -> Option<ParsedTag> {
    let bytes = tag.as_bytes();
    if bytes.len() < 2 || bytes[0] != b'<' || *bytes.last()? != b'>' {
        return None;
    }
    let limit = bytes.len() - 1;
    let mut i = 1;
    while i < limit && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    let name_start = i;
    while i < limit
        && !bytes[i].is_ascii_whitespace()
        && bytes[i] != b'/'
        && bytes[i] != b'>'
    {
        i += 1;
    }
    if name_start == i {
        return None;
    }
    let name = tag[name_start..i].to_ascii_lowercase();
    let mut attrs = Vec::new();
    while i < limit {
        let lead_start = i;
        while i < limit && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= limit {
            break;
        }
        if bytes[i] == b'/' {
            i += 1;
            continue;
        }
        if bytes[i] == b'>' {
            break;
        }
        let attr_start = i;
        while i < limit
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
            && bytes[i] != b'>'
        {
            i += 1;
        }
        if attr_start == i {
            i += 1;
            continue;
        }
        let attr_name = tag[attr_start..i].to_ascii_lowercase();
        let mut j = i;
        while j < limit && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        let mut end = i;
        let mut value = None;
        if j < limit && bytes[j] == b'=' {
            j += 1;
            while j < limit && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < limit {
                if bytes[j] == b'"' || bytes[j] == b'\'' {
                    let quote = bytes[j];
                    let value_start = j + 1;
                    let mut k = value_start;
                    while k < limit && bytes[k] != quote {
                        k += 1;
                    }
                    value = Some((value_start, k));
                    end = if k < limit { k + 1 } else { k };
                } else {
                    let value_start = j;
                    let mut k = j;
                    while k < limit
                        && !bytes[k].is_ascii_whitespace()
                        && bytes[k] != b'>'
                    {
                        k += 1;
                    }
                    value = Some((value_start, k));
                    end = k;
                }
            } else {
                end = j;
            }
        }
        attrs.push(TagAttr {
            name: attr_name,
            lead_start,
            end,
            value,
        });
        i = end.max(attr_start + 1);
    }
    Some(ParsedTag { name, attrs })
}

fn attr_value<'a>(tag: &'a str, parsed: &ParsedTag, name: &str) -> Option<&'a str> {
    parsed
        .attrs
        .iter()
        .find(|attr| attr.name == name)
        .and_then(|attr| attr.value)
        .map(|(start, end)| &tag[start..end])
}

fn remove_attr(tag: &str, attr: &TagAttr) -> String {
    let mut out = String::with_capacity(tag.len() - (attr.end - attr.lead_start));
    out.push_str(&tag[..attr.lead_start]);
    out.push_str(&tag[attr.end..]);
    out
}

fn apply_replacements(original: &str, mut replacements: Vec<(usize, usize, String)>) -> String {
    replacements.sort_by_key(|(start, _, _)| *start);
    let mut out = String::with_capacity(original.len());
    let mut pos = 0;
    for (start, end, text) in replacements {
        if start < pos || end > original.len() {
            continue;
        }
        out.push_str(&original[pos..start]);
        out.push_str(&text);
        pos = end;
    }
    out.push_str(&original[pos..]);
    out
}

fn tag_end(html: &str, start: usize) -> Option<usize> {
    let bytes = html.as_bytes();
    let mut i = start + 1;
    let mut quote = 0u8;
    while i < bytes.len() {
        let byte = bytes[i];
        if quote != 0 {
            if byte == quote {
                quote = 0;
            }
        } else if byte == b'"' || byte == b'\'' {
            quote = byte;
        } else if byte == b'>' {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn find_close_tag(html: &str, from: usize, name: &str) -> Option<(usize, usize, usize)> {
    let bytes = html.as_bytes();
    let needle = name.as_bytes();
    let mut i = from;
    while i + 2 + needle.len() <= bytes.len() {
        if bytes[i] == b'<' && bytes[i + 1] == b'/' {
            let mut matches = true;
            for (offset, expected) in needle.iter().enumerate() {
                if !bytes[i + 2 + offset].eq_ignore_ascii_case(expected) {
                    matches = false;
                    break;
                }
            }
            let after = i + 2 + needle.len();
            if matches
                && after <= bytes.len()
                && (after == bytes.len()
                    || bytes[after] == b'>'
                    || bytes[after] == b'/'
                    || bytes[after].is_ascii_whitespace())
                && let Some(rel) = html[after..].find('>')
            {
                return Some((from, i, after + rel + 1));
            }
        }
        i += 1;
    }
    None
}

fn resolve_local(folder: &Path, base: &Path, reference: &str) -> Option<PathBuf> {
    let reference = reference.trim();
    if reference.is_empty() || reference.starts_with('#') || reference.starts_with("//") {
        return None;
    }
    let path_part = reference.split(['?', '#']).next().unwrap_or("");
    if path_part.is_empty()
        || path_part.starts_with('/')
        || path_part.starts_with('\\')
        || path_part.contains('\\')
        || path_part.contains(':')
    {
        return None;
    }
    let decoded = percent_decode(path_part)?;
    if decoded.contains('\0') {
        return None;
    }
    let mut relative = PathBuf::new();
    for component in Path::new(&decoded).components() {
        match component {
            Component::Normal(part) => relative.push(part),
            Component::CurDir => {}
            _ => return None,
        }
    }
    if relative.as_os_str().is_empty() {
        return None;
    }
    let resolved = base.join(relative).canonicalize().ok()?;
    if !resolved.starts_with(folder) || !resolved.is_file() {
        return None;
    }
    Some(resolved)
}

fn read_local_file(path: &Path) -> Option<Vec<u8>> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_HTML as u64 {
        return None;
    }
    let file = fs::File::open(path).ok()?;
    let mut bytes = Vec::with_capacity(usize::try_from(metadata.len()).unwrap_or(0));
    file.take(MAX_HTML as u64 + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() <= MAX_HTML).then_some(bytes)
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let high = hex_value(bytes[i + 1])?;
            let low = hex_value(bytes[i + 2])?;
            out.push(high * 16 + low);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn mime_for(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match extension.as_str() {
        "css" => "text/css",
        "js" | "mjs" => "text/javascript",
        "json" => "application/json",
        "html" | "htm" => "text/html",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "bmp" => "image/bmp",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "eot" => "application/vnd.ms-fontobject",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "m4a" => "audio/mp4",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "wasm" => "application/wasm",
        "txt" => "text/plain",
        _ => "application/octet-stream",
    }
}

fn escape_raw_close(text: &str, name: &str) -> String {
    let needle = format!("</{name}");
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find(&needle) {
        let at = pos + rel;
        out.push_str(&text[pos..at]);
        out.push_str("<\\/");
        out.push_str(&text[at + 2..at + needle.len()]);
        pos = at + needle.len();
    }
    out.push_str(&text[pos..]);
    out
}

fn escape_attr(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

fn inline_css(
    css: &str,
    folder: &Path,
    base: &Path,
    max_len: usize,
    capped: &mut bool,
) -> String {
    let bytes = css.as_bytes();
    let mut out = String::with_capacity(css.len().min(max_len.max(css.len())));
    let mut projected = css.len();
    let mut i = 0;
    while i < bytes.len() {
        let j = find_css_special(css, i);
        if j > i {
            out.push_str(&css[i..j]);
            i = j;
            if i >= bytes.len() {
                break;
            }
        }
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            let end = css[i + 2..]
                .find("*/")
                .map(|p| (i + 2 + p + 2).min(bytes.len()))
                .unwrap_or(bytes.len());
            out.push_str(&css[i..end]);
            i = end;
            continue;
        }
        if bytes[i] == b'\'' || bytes[i] == b'"' {
            let quote = bytes[i];
            let mut k = i + 1;
            while k < bytes.len() {
                if bytes[k] == b'\\' {
                    k = (k + 2).min(bytes.len());
                    continue;
                }
                if bytes[k] == quote {
                    k += 1;
                    break;
                }
                k += 1;
            }
            let end = k.min(bytes.len());
            out.push_str(&css[i..end]);
            i = end;
            continue;
        }
        let Some((inner_start, inner_end, after)) = parse_css_url(css, i) else {
            out.push_str(&css[i..i + 1]);
            i += 1;
            continue;
        };
        let original = &css[i..after];
        let reference = &css[inner_start..inner_end];
        if let Some(uri) = local_data_uri(folder, base, reference) {
            let replacement = format!("url({uri})");
            if projected - original.len() + replacement.len() <= max_len {
                projected = projected - original.len() + replacement.len();
                out.push_str(&replacement);
                i = after;
                continue;
            }
            *capped = true;
        }
        out.push_str(original);
        i = after;
    }
    out
}

fn find_css_special(css: &str, from: usize) -> usize {
    let bytes = css.as_bytes();
    let mut j = from;
    while j < bytes.len() {
        if bytes[j] == b'/' && j + 1 < bytes.len() && bytes[j + 1] == b'*' {
            return j;
        }
        if bytes[j] == b'\'' || bytes[j] == b'"' {
            return j;
        }
        if (bytes[j] == b'u' || bytes[j] == b'U')
            && j + 3 < bytes.len()
            && (bytes[j + 1] == b'r' || bytes[j + 1] == b'R')
            && (bytes[j + 2] == b'l' || bytes[j + 2] == b'L')
            && bytes[j + 3] == b'('
        {
            return j;
        }
        j += 1;
    }
    bytes.len()
}

fn parse_css_url(css: &str, open: usize) -> Option<(usize, usize, usize)> {
    let bytes = css.as_bytes();
    let mut k = open + 4;
    while k < bytes.len() && bytes[k].is_ascii_whitespace() {
        k += 1;
    }
    if k >= bytes.len() {
        return None;
    }
    if bytes[k] == b'"' || bytes[k] == b'\'' {
        let quote = bytes[k];
        let start = k + 1;
        let mut end = start;
        while end < bytes.len() && bytes[end] != quote {
            end += 1;
        }
        if end >= bytes.len() {
            return None;
        }
        let mut p = end + 1;
        while p < bytes.len() && bytes[p].is_ascii_whitespace() {
            p += 1;
        }
        if p < bytes.len() && bytes[p] == b')' {
            Some((start, end, p + 1))
        } else {
            None
        }
    } else {
        let start = k;
        let mut end = start;
        while end < bytes.len() && bytes[end] != b')' {
            end += 1;
        }
        if end >= bytes.len() {
            return None;
        }
        let mut trimmed = end;
        while trimmed > start && bytes[trimmed - 1].is_ascii_whitespace() {
            trimmed -= 1;
        }
        Some((start, trimmed, end + 1))
    }
}

fn local_data_uri(folder: &Path, base: &Path, reference: &str) -> Option<String> {
    let path = resolve_local(folder, base, reference)?;
    let bytes = read_local_file(&path)?;
    let mime = mime_for(&path);
    Some(format!("data:{mime};base64,{}", STANDARD.encode(&bytes)))
}

/// `listData`: the files under the plugin's `data/`, relative and forward-slashed, sorted per
/// directory and capped at [`MAX_DATA_FILES`]. Symlinks are not followed and a missing folder is
/// an empty list, as the legacy `readdirSync` catch was.
pub fn data_files(store: &PluginStore, id: &PluginId) -> Vec<String> {
    data_listing(&store.data_dir(id)).0
}

/// The listing plus whether the walk stopped at the cap (a folder with exactly the cap's count
/// would otherwise claim it had more).
fn data_listing(root: &Path) -> (Vec<String>, bool) {
    let mut walk = Walk {
        files: Vec::new(),
        stopped: false,
    };
    walk.dir(root, "");
    (walk.files, walk.stopped)
}

struct Walk {
    files: Vec<String>,
    stopped: bool,
}

impl Walk {
    fn dir(&mut self, dir: &Path, prefix: &str) {
        if self.stopped {
            return;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let mut names: Vec<String> = entries
            .flatten()
            .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
            .collect();
        names.sort();
        for name in names {
            let path = dir.join(&name);
            let Ok(metadata) = fs::symlink_metadata(&path) else {
                continue;
            };
            let relative = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            if metadata.is_dir() {
                self.dir(&path, &relative);
            } else if metadata.is_file() {
                if self.files.len() >= MAX_DATA_FILES {
                    self.stopped = true;
                    return;
                }
                self.files.push(relative);
            }
            if self.stopped {
                return;
            }
        }
    }
}

/// `readData`: one file of `data/` as UTF-8, at most [`MAX_DATA_READ`] bytes. A symlink is refused
/// instead of followed, even when it points inside: the file the panel reads is the file it named.
pub fn data_read(store: &PluginStore, id: &PluginId, name: &str) -> Result<String, PanelError> {
    let root = store.data_dir(id);
    let target = data_path(&root, name)?;
    let metadata = fs::symlink_metadata(&target).map_err(|_| PanelError::DataMissing {
        path: name.to_owned(),
    })?;
    if metadata.file_type().is_symlink() {
        return Err(PanelError::DataOutside {
            path: name.to_owned(),
        });
    }
    if !metadata.is_file() {
        return Err(PanelError::DataMissing {
            path: name.to_owned(),
        });
    }
    if metadata.len() > MAX_DATA_READ {
        return Err(PanelError::DataTooLarge {
            path: name.to_owned(),
            max: MAX_DATA_READ,
        });
    }
    let bytes = fs::read(&target)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// `writeData`: one file of `data/`, at most [`MAX_DATA_WRITE`] bytes, `0600` in `0700` folders,
/// written through a temporary in the same folder so a cut write never replaces a good file.
pub fn data_write(
    store: &PluginStore,
    id: &PluginId,
    name: &str,
    content: &str,
) -> Result<usize, PanelError> {
    if content.len() > MAX_DATA_WRITE {
        return Err(PanelError::DataTooLarge {
            path: name.to_owned(),
            max: MAX_DATA_WRITE as u64,
        });
    }
    let root = store.data_dir(id);
    let target = data_path(&root, name)?;
    let parent = target.parent().ok_or_else(|| PanelError::DataOutside {
        path: name.to_owned(),
    })?;
    crate::platform::fs::create_dir_all_private(parent)?;
    // After the folders exist, the canonical parent is what proves the write cannot land outside.
    let real_root = root.canonicalize().map_err(|_| PanelError::DataMissing {
        path: name.to_owned(),
    })?;
    let real_parent = parent.canonicalize()?;
    if !real_parent.starts_with(&real_root) {
        return Err(PanelError::DataOutside {
            path: name.to_owned(),
        });
    }
    if let Ok(metadata) = fs::symlink_metadata(&target)
        && !metadata.is_file()
    {
        return Err(PanelError::DataOutside {
            path: name.to_owned(),
        });
    }
    let temp = parent.join(format!(".write-{}", uuid::Uuid::new_v4()));
    let written = (|| -> io::Result<()> {
        let mut file = crate::platform::fs::open_options_private()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temp, &target)
    })();
    if let Err(error) = written {
        let _ = fs::remove_file(&temp);
        return Err(error.into());
    }
    Ok(content.len())
}

/// One name inside `data/`: relative and made only of plain components. `..`, `.`, an absolute
/// path, a drive prefix and a NUL are refused before anything touches the disk.
fn data_path(root: &Path, name: &str) -> Result<PathBuf, PanelError> {
    let outside = || PanelError::DataOutside {
        path: name.to_owned(),
    };
    if name.is_empty() || name.contains('\0') {
        return Err(outside());
    }
    let relative = Path::new(name);
    if !relative.is_relative()
        || !relative
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(outside());
    }
    Ok(root.join(relative))
}

/// The configuration view (`config`): typed values with their defaults, secret status and grants.
pub fn config_read(
    database: &Path,
    keyring: Option<&dyn Keyring>,
    store: &PluginStore,
    id: &PluginId,
) -> Result<PluginConfigView, PanelError> {
    let installed = store.get(id)?.ok_or_else(|| PanelError::NotInstalled {
        id: id.as_str().to_owned(),
    })?;
    let database = Store::open(database)?;
    Ok(config_view(&database, id, &installed.manifest, keyring)?)
}

/// Saves a partial configuration (`saveConfig`) and closes the runtime so the next launch reads
/// the new values and the new secrets. Returns the new view.
pub fn config_save(
    database: &Path,
    keyring: Option<&dyn Keyring>,
    supervisor: Option<&Supervisor>,
    store: &PluginStore,
    id: &PluginId,
    patch: ConfigPatch,
) -> Result<PluginConfigView, PanelError> {
    let installed = store.get(id)?.ok_or_else(|| PanelError::NotInstalled {
        id: id.as_str().to_owned(),
    })?;
    let database = Store::open(database)?;
    let view = save_config(&database, id, &installed.manifest, keyring, patch, now_ms())?;
    if let Some(supervisor) = supervisor {
        supervisor.config_saved(id);
    }
    Ok(view)
}

/// `context`: the language and the ids the panel was opened with. `projectRoot` is only present
/// when the project has a folder; nothing is invented for a project the host does not know.
pub fn context(job: &Job, id: &PluginId, project_id: Option<&str>, task_id: Option<&str>) -> Value {
    let mut out = json!({
        "pluginId": id.as_str(),
        "language": job.language,
    });
    if let Some(project) = project_id {
        out["projectId"] = json!(project);
        if let Some(root) = job.project_root(project) {
            if !root.as_os_str().is_empty() {
                out["projectRoot"] = json!(root.display().to_string());
            }
        }
    }
    if let Some(task) = task_id {
        out["taskId"] = json!(task);
    }
    out
}

/// `messages`: the plugin's i18n bundle. Every locale file is contained in the installed folder,
/// skips unreadable ones and keeps only non-blank string values, as the legacy loader did.
pub fn messages(
    store: &PluginStore,
    id: &PluginId,
    language: &str,
) -> Result<Messages, PanelError> {
    let installed = store.get(id)?.ok_or_else(|| PanelError::NotInstalled {
        id: id.as_str().to_owned(),
    })?;
    let (default, locales): (String, BTreeMap<String, String>) = match &installed.manifest.i18n {
        Some(i18n) => (i18n.default.clone(), i18n.locales.clone()),
        None => ("en".to_owned(), BTreeMap::new()),
    };
    let mut messages = serde_json::Map::new();
    if let Ok(folder) = installed.dir.canonicalize() {
        for (locale, file) in locales.iter().take(MAX_LOCALES) {
            if let Some(dict) = locale_file(&folder, file) {
                messages.insert(locale.clone(), Value::Object(dict));
            }
        }
    }
    let dict = messages
        .get(language)
        .or_else(|| messages.get(&default))
        .cloned()
        .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
    Ok(Messages {
        language: language.to_owned(),
        default,
        dict: dict.as_object().cloned().unwrap_or_default(),
        messages,
    })
}

fn locale_file(folder: &Path, file: &str) -> Option<serde_json::Map<String, Value>> {
    let resolved = folder.join(file).canonicalize().ok()?;
    if !resolved.starts_with(folder) || !resolved.is_file() {
        return None;
    }
    if fs::metadata(&resolved).ok()?.len() > MAX_LOCALE_BYTES {
        return None;
    }
    let raw = fs::read(&resolved).ok()?;
    let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(&raw) else {
        return None;
    };
    let dict: serde_json::Map<String, Value> = map
        .into_iter()
        .filter(|(_, value)| {
            value
                .as_str()
                .is_some_and(|text| !text.trim().is_empty())
        })
        .collect();
    (!dict.is_empty()).then_some(dict)
}

/// `plugin.panel.tool`: one tool on the plugin's own MCP server. The plugin must be enabled, be an
/// MCP plugin, and list the tool name in the handshake the supervisor already keeps; the result is
/// the body a turn's plugin call returns. See the module docs about the approval gate.
pub fn tool(
    supervisor: &Supervisor,
    store: &PluginStore,
    id: &PluginId,
    tool: &str,
    arguments: Value,
) -> Result<Value, PanelError> {
    let installed = store.get(id)?.ok_or_else(|| PanelError::NotInstalled {
        id: id.as_str().to_owned(),
    })?;
    if !installed.enabled {
        return Err(PanelError::Disabled {
            id: id.as_str().to_owned(),
        });
    }
    if installed.manifest.kind != PluginKind::Mcp {
        return Err(PanelError::NotMcp {
            id: id.as_str().to_owned(),
        });
    }
    let arguments = match arguments {
        Value::Object(fields) => Value::Object(fields),
        Value::Null => Value::Object(serde_json::Map::new()),
        _ => {
            return Err(PanelError::Malformed(
                "args must be a JSON object".into(),
            ));
        }
    };
    let status = supervisor.start(id)?;
    if status.tool(tool).is_none() {
        return Err(PanelError::UnknownTool {
            name: installed.manifest.name.clone(),
            tool: tool.to_owned(),
        });
    }
    let result = supervisor.call(id, tool, arguments, TOOL_TIMEOUT)?;
    super::turn::result_body(&result).map_err(PanelError::ToolFailed)
}

/// `openExternal` / `openFolder`: https links go through [`crate::open_url`], folders through
/// [`crate::fs_open`] with its containment check. The allowed roots are the shell's own plus the
/// plugin's folder and `data/`; anything else is refused (the legacy let a panel open any path).
pub fn open(
    store: &PluginStore,
    id: Option<&PluginId>,
    kind: &str,
    target: &str,
    roots: &[PathBuf],
) -> Result<Value, PanelError> {
    match kind {
        "external" => {
            let link = crate::open_url::validate(target)
                .map_err(|error| PanelError::Rejected(error.to_string()))?;
            crate::open_url::spawn(crate::fs_open::Platform::current(), link)
                .map_err(|error| PanelError::Rejected(format!("Cannot launch the browser: {error}")))?;
            Ok(json!({ "kind": kind, "target": target }))
        }
        "folder" => {
            let mut allowed = roots.to_vec();
            if let Some(id) = id {
                allowed.push(store.folder(id));
                allowed.push(store.data_dir(id));
            }
            let reply = crate::fs_open::run(
                crate::fs_open::Platform::current(),
                crate::fs_open::OPEN,
                &json!({ "path": target }),
                &allowed,
                crate::fs_open::spawn,
            );
            if reply["ok"] != true {
                let error = reply["error"].as_str().unwrap_or("the folder cannot be opened");
                return Err(PanelError::Rejected(error.to_owned()));
            }
            Ok(json!({ "kind": kind, "target": target }))
        }
        other => Err(PanelError::Malformed(format!(
            "kind {other:?} is not external or folder"
        ))),
    }
}

/// The shell's entry point: every post is answered through `emit` from its own thread, so neither
/// the disk nor a plugin process can block the event thread (rule 45). The reply is [`REPLY`].
pub fn handle(action: &'static str, data: Value, job: Job, emit: Emit) {
    if !COMMANDS.contains(&action) {
        emit(REPLY, reply(action, &data, Err(PanelError::Malformed(format!(
            "unknown panel post {action}"
        )))));
        return;
    }
    let worker = emit.clone();
    let spawned = thread::Builder::new()
        .name("ada-plugin-panel".into())
        .spawn(move || {
            let value = answer(action, &data, &job);
            worker(REPLY, value);
        });
    if let Err(error) = spawned {
        emit(REPLY, reply(action, &json!({}), Err(PanelError::Io(error))));
    }
}

/// Computes one answer. `Err` is turned into the `{ rid, op, ok: false, error }` shape; no panic
/// path exists for a post.
fn answer(action: &'static str, data: &Value, job: &Job) -> Value {
    match dispatch(action, data, job) {
        Ok(payload) => reply(action, data, Ok(payload)),
        Err(error) => reply(action, data, Err(error)),
    }
}

fn dispatch(action: &str, data: &Value, job: &Job) -> Result<Value, PanelError> {
    match action {
        CONTENT => {
            let input: ContentInput = parse(data)?;
            let store = PluginStore::open(&job.data_dir)?;
            let content = content(&store, &plugin_id(&input.plugin_id)?, input.view.as_deref())?;
            Ok(json!(content))
        }
        DATA => {
            let input: DataInput = parse(data)?;
            let store = PluginStore::open(&job.data_dir)?;
            let id = plugin_id(&input.plugin_id)?;
            match input.op.as_str() {
                "list" => {
                    let (files, truncated) = data_listing(&store.data_dir(&id));
                    Ok(json!({ "files": files, "count": files.len(), "truncated": truncated }))
                }
                "read" => {
                    let name = input.path.as_deref().ok_or_else(|| {
                        PanelError::Malformed("readData needs path".into())
                    })?;
                    let text = data_read(&store, &id, name)?;
                    Ok(json!({ "path": name, "text": text, "bytes": text.len() }))
                }
                "write" => {
                    let name = input.path.as_deref().ok_or_else(|| {
                        PanelError::Malformed("writeData needs path".into())
                    })?;
                    let content = input.data.as_deref().ok_or_else(|| {
                        PanelError::Malformed("writeData needs data".into())
                    })?;
                    let bytes = data_write(&store, &id, name, content)?;
                    Ok(json!({ "path": name, "bytes": bytes }))
                }
                other => Err(PanelError::UnknownDataOp {
                    op: other.to_owned(),
                }),
            }
        }
        CONFIG => {
            let input: ConfigInput = parse(data)?;
            let store = PluginStore::open(&job.data_dir)?;
            let id = plugin_id(&input.plugin_id)?;
            let keyring = job.keyring.as_deref();
            let view = match input.patch {
                None => config_read(&job.database, keyring, &store, &id)?,
                Some(patch) => {
                    let patch: ConfigPatch = serde_json::from_value(patch)
                        .map_err(|error| PanelError::Malformed(error.to_string()))?;
                    let view = config_save(
                        &job.database,
                        keyring,
                        job.supervisor.as_deref(),
                        &store,
                        &id,
                        patch,
                    )?;
                    // The next start of the settings server reads the saved values.
                    if let Some(servers) = &job.servers {
                        servers.stop(&id);
                    }
                    // The panel reloads with the new values: its bridge starts again with it.
                    if let Some(vnc) = &job.vnc {
                        vnc.stop(&id);
                    }
                    view
                }
            };
            Ok(json!({ "config": view }))
        }
        CONTEXT => {
            let input: ContextInput = parse(data)?;
            let id = plugin_id(&input.plugin_id)?;
            Ok(context(
                job,
                &id,
                input.project_id.as_deref(),
                input.task_id.as_deref(),
            ))
        }
        TOOL => {
            let input: ToolInput = parse(data)?;
            let store = PluginStore::open(&job.data_dir)?;
            let id = plugin_id(&input.plugin_id)?;
            let supervisor = job.supervisor.as_deref().ok_or(PanelError::NoRuntime)?;
            tool(supervisor, &store, &id, &input.tool, input.args)
        }
        MESSAGES => {
            let input: MessagesInput = parse(data)?;
            let store = PluginStore::open(&job.data_dir)?;
            let id = plugin_id(&input.plugin_id)?;
            Ok(json!(messages(&store, &id, &input.language)?))
        }
        OPEN => {
            let input: OpenInput = parse(data)?;
            let store = PluginStore::open(&job.data_dir)?;
            let id = input
                .plugin_id
                .as_deref()
                .map(plugin_id)
                .transpose()?;
            open(&store, id.as_ref(), &input.kind, &input.target, &job.roots)
        }
        VNC_START => {
            let input: VncStartInput = parse(data)?;
            let store = PluginStore::open(&job.data_dir)?;
            let id = plugin_id(&input.plugin_id)?;
            enabled_plugin(&store, &id)?;
            let port = super::vnc::validate_port(input.port)?;
            let vnc = job.vnc.as_deref().ok_or(PanelError::NoVnc)?;
            Ok(json!(vnc.start(&id, port)?))
        }
        VNC_STOP => {
            let input: PluginInput = parse(data)?;
            let id = plugin_id(&input.plugin_id)?;
            let stopped = job.vnc.as_deref().is_some_and(|vnc| vnc.stop(&id));
            Ok(json!({ "stopped": stopped }))
        }
        EXPORT_PDF => {
            let input: ExportPdfInput = parse(data)?;
            if let Some(id_str) = input.plugin_id.as_deref() {
                let store = PluginStore::open(&job.data_dir)?;
                let id = plugin_id(id_str)?;
                enabled_plugin(&store, &id)?;
            }
            let pdf_input = crate::pdf::PdfExportInput {
                rid: None,
                html: input.html,
                title: input.title,
                filename: input.filename,
                attachments: input.attachments,
            };
            match crate::pdf::export(&pdf_input)
                .map_err(|error| PanelError::Rejected(error.to_string()))?
            {
                crate::pdf::ExportOutcome::Saved { path, filename } => Ok(json!({
                    "path": path.to_string_lossy(),
                    "filename": filename,
                })),
                crate::pdf::ExportOutcome::Cancelled => Ok(Value::Null),
            }
        }
        other => Err(PanelError::Malformed(format!(
            "unknown panel post {other}"
        ))),
    }
}

fn parse<T: for<'de> Deserialize<'de>>(data: &Value) -> Result<T, PanelError> {
    serde_json::from_value(data.clone()).map_err(|error| PanelError::Malformed(error.to_string()))
}

fn plugin_id(text: &str) -> Result<PluginId, PanelError> {
    PluginId::new(text).map_err(|error| PanelError::Malformed(error.to_string()))
}

/// The plugin must be installed and enabled before the host opens anything for it.
fn enabled_plugin(store: &PluginStore, id: &PluginId) -> Result<(), PanelError> {
    let installed = store.get(id)?.ok_or_else(|| PanelError::NotInstalled {
        id: id.as_str().to_owned(),
    })?;
    if !installed.enabled {
        return Err(PanelError::Disabled {
            id: id.as_str().to_owned(),
        });
    }
    Ok(())
}

/// `{ rid, op, ok, data | error }`, the shape [`crate::sessions`] uses.
fn reply(action: &str, data: &Value, outcome: Result<Value, PanelError>) -> Value {
    let rid = data.get("rid").cloned().unwrap_or(Value::Null);
    let op = action
        .strip_prefix("plugin.panel.")
        .unwrap_or(action)
        .to_owned();
    match outcome {
        Ok(payload) => json!({ "rid": rid, "op": op, "ok": true, "data": payload }),
        Err(error) => json!({ "rid": rid, "op": op, "ok": false, "error": error.to_string() }),
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ContentInput {
    #[serde(default, rename = "rid")]
    _rid: Value,
    plugin_id: String,
    #[serde(default)]
    view: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DataInput {
    #[serde(default, rename = "rid")]
    _rid: Value,
    plugin_id: String,
    op: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    data: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConfigInput {
    #[serde(default, rename = "rid")]
    _rid: Value,
    plugin_id: String,
    #[serde(default)]
    patch: Option<Value>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ContextInput {
    #[serde(default, rename = "rid")]
    _rid: Value,
    plugin_id: String,
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    task_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ToolInput {
    #[serde(default, rename = "rid")]
    _rid: Value,
    plugin_id: String,
    tool: String,
    #[serde(default)]
    args: Value,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MessagesInput {
    #[serde(default, rename = "rid")]
    _rid: Value,
    plugin_id: String,
    language: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OpenInput {
    #[serde(default, rename = "rid")]
    _rid: Value,
    #[serde(default)]
    plugin_id: Option<String>,
    kind: String,
    target: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct VncStartInput {
    #[serde(default, rename = "rid")]
    _rid: Value,
    plugin_id: String,
    port: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PluginInput {
    #[serde(default, rename = "rid")]
    _rid: Value,
    plugin_id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExportPdfInput {
    #[serde(default, rename = "rid")]
    _rid: Value,
    #[serde(default)]
    plugin_id: Option<String>,
    html: String,
    title: String,
    #[serde(default)]
    filename: Option<String>,
    #[serde(default)]
    attachments: Vec<crate::pdf::PdfAttachment>,
}
