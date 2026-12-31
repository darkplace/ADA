//! The NSH host: embeds the target's NSH `AppView` and talks to the TSX views through the
//! `nsh/host` channel.
//!
//! * Rust to TSX: launch parameters (`host.params`, read once when the app starts) carry the first
//!   data snapshot, the first screen and the locale; later data and navigation are host events
//!   (`HostChannel::send`, heard by `host.on`): `ada.snapshot` and `ada.navigate`. A system-tray
//!   entry posts `ada.tray.action` with `{ "action": "new" | "settings" }`, the port of the legacy
//!   `tray:action` (see [`crate::tray`]). `ada.window.chrome` carries
//!   `{ "decorations": "client" | "server" }` once per mount: `client` means the views draw the
//!   window bar (Linux client-side decorations and the Windows host's frameless chrome) and
//!   `server` means the compositor draws it and the views hide their title bar (see
//!   [`crate::window::Chrome`]).
//!   `ada.window.action` carries `{ "action": "hide" | "show" | "focus" }` on macOS/Windows when
//!   the tray or a second launch asks for the window lifecycle: the views execute it with
//!   `nsh/desktop`'s `currentWindow()` because the NSH standalone runner owns the native window
//!   (see [`crate::window::ACTION`]); with no views mounted it is a documented no-op.
//! * TSX to Rust: posts (`host.post`, handled by `HostChannel::handle`): `ada.state` reports the
//!   active screen, locale and counts; `ada.refresh` asks for a data reload; `ada.project.create`,
//!   `ada.project.save`, `ada.project.delete`, `ada.task.create`, `ada.task.save`, `ada.task.delete`,
//!   `ada.task.cancel`, `ada.task.retry`, `ada.task.export`, `ada.provider.key.set`,
//!   `ada.provider.key.clear`, `ada.secret.key.set`, `ada.secret.key.clear`, `ada.settings.provider.set`, `ada.settings.save`, `ada.settings.reset` and `ada.setup.complete` ask for a write (see
//!   [`crate::commands`] and [`crate::providers`]). `ada.settings.import` opens the host's JSON file
//!   dialog on its own thread and applies the document it reads (see [`crate::settings`]); it is
//!   answered with a fresh `ada.snapshot` and then `ada.mutation`, like a save.
//!   `ada.task.open` asks for one task's messages and its newest events;
//!   `ada.task.history` asks for the page of events before a given one and is answered with the
//!   `ada.task.history` host event (see [`crate::task_history`]), never reloading the snapshot.
//!   `ada.fs.openPath` and `ada.fs.revealPath` open a path in the system's file manager and are
//!   answered with the `ada.fs.opened` host event (see [`crate::fs_open`]); they never reload the
//!   snapshot.
//!   `ada.fs.pickSave` and `ada.fs.pickFile` open the system's save and open dialogs through the
//!   XDG portal and are answered with the `ada.fs.picked` host event; `ada.fs.writeText` writes a
//!   text file and is answered with `ada.fs.written`, and `ada.fs.readText` reads a picked text
//!   file and is answered with `ada.fs.read` (see [`crate::fs_pick`]). Each runs on its own
//!   thread and never reloads the snapshot.
//!   `ada.shell.openUrl` opens an https link with the system's browser and is answered with the
//!   `ada.shell.opened` host event (see [`crate::open_url`]); it starts the browser without waiting
//!   for it and never reloads the snapshot.
//!   `ada.sessions.prune.preview` and `ada.sessions.prune` run the Sessions retention cleanup (see
//!   [`crate::sessions`]); they are answered with `ada.sessions.prune.reply`, preceded by a fresh
//!   `ada.snapshot` when rows changed.
//!   `ada.glyphs.catalog` returns the cached models.dev provider/model logo map at once and
//!   schedules a background refresh when the cache is missing or older than 24 h; it is answered
//!   with the `ada.glyphs.catalog` host event (`{ ok, providers, models }`), emitted again when
//!   the refresh persists an updated cache (see [`crate::brand_glyphs`]).
//!   `ada.chat.patch.decide` settles the waiting patch of a turn on a worker thread and is answered
//!   with the `ada.chat.patch` host event (`{ ok, patch }`), preceded by a fresh snapshot (see
//!   [`crate::chat`] and [`crate::patch`]).
//!   `ada.window.minimize`, `ada.window.toggle_maximize`, `ada.window.close` and `ada.window.drag`
//!   act on the GPUI window (see [`crate::window`]); they get no reply and never reload the
//!   snapshot.
//!   `ada.panel.state`, `ada.panel.notes` and `ada.panel.work` drive the right-hand dock (see
//!   [`crate::panel`]); they are answered with the `ada.panel.state` and `ada.panel.reply` events
//!   and never reload the snapshot.
//!   `plugin.panel.content`, `plugin.panel.data`, `plugin.panel.config`, `plugin.panel.context`,
//!   `plugin.panel.tool`, `plugin.panel.messages`, `plugin.panel.open`,
//!   `plugin.panel.vnc.start` and `plugin.panel.vnc.stop` are the bridge of a plugin's own WebView
//!   panel (see [`crate::plugins::panel`]); each runs on its own thread and is answered with the
//!   `plugin.panel.reply` host event, never reloading the snapshot.
//!   `plugins.list`, `plugins.install.folder`, `plugins.registry.search`,
//!   `plugins.install.registry`, `plugins.update`, `plugins.update.check`, `plugins.enable`,
//!   `plugins.remove`, `plugins.test`, `plugins.logs`, `plugins.usage` and `plugins.config` are the
//!   Plugins page
//!   (see [`crate::plugins::page`]); each runs on its own thread, is answered with the
//!   `plugins.reply` host event, and a post that changed the store makes the shell send the
//!   `plugins` event afterwards. `plugins.server.start`, `plugins.server.stop` and
//!   `plugins.server.status` are the local settings server of a plugin (see
//!   [`crate::plugins::server`]); they answer with the same `plugins.reply` event and run on their
//!   own thread, because a start waits up to ten seconds for the plugin.
//!   `ada.terminal.start`, `ada.terminal.input` and `ada.terminal.stop` drive the Terminal panel
//!   (see [`crate::terminal`]); they are answered with the `ada.terminal.started|data|exit|error`
//!   host events and never reload the snapshot.
//!   `generate.request` and `generate.cancel` drive the Generate panel (see [`crate::media`]); a job
//!   runs on its own thread and answers with the `generate.queued|progress|done|error|cancelled`
//!   host events, never blocking the shell and never reloading the snapshot.
//!   `assets.library`, `media.url` and `media.bytes` list the project's media, resolve one id to
//!   a file and return its bytes as base64 for a view that draws them (see [`crate::library`]);
//!   each runs on its own thread and never reloads the snapshot.
//!   `assets.gpu.status`, `assets.gpu.release` and `assets.engine.test` drive Settings → Assets
//!   (see [`crate::assets`]); each runs on its own thread and answers with an event of the same
//!   name, so neither the driver nor an engine can block the shell.
//!   `builder.backend.status` and `builder.backend.configure` check the detected CLI coding
//!   agents and choose the Builder backend (see [`crate::builder::backend`]); both are answered
//!   with the `builder.backend` host event.
//!   `builder.start`, `builder.cancel` and `builder.runs` drive the Builder's runs (see
//!   [`crate::builder::runs`]); a build runs a detected agent on its own thread and answers with
//!   the `builder.run` and `builder.runs` host events, never reloading the snapshot.
//!   `builder.play` opens the Builder workspace output on a worker thread (see
//!   [`crate::builder::play`]) and is answered with the `builder.play` host event; it never
//!   reloads the snapshot.
//!   `builder.media.import` copies the chosen build files into the project's media library on a
//!   worker thread (see [`crate::builder::media`]) and is answered with the `builder.media` host
//!   event; it never reloads the snapshot.
//!   `ada.errand.list`, `ada.errand.save`, `ada.errand.start`, `ada.errand.stop`,
//!   `ada.errand.restart`, `ada.errand.delete` and `ada.errand.log` drive the project errands
//!   (see [`crate::errands`]); each runs on a worker thread and is answered with an event of the
//!   same name (`{ requestId, ok, ... }`), while `ada.errand.changed` reports lifecycle and new
//!   output (throttled to at most one per second); they never reload the snapshot.
//!   `integrations.check` probes one integration on a worker thread and is answered with the
//!   `integrations.status` host event (see [`crate::integrations`]); it never reloads the snapshot.
//!   `integrations.jev.test`, a post with no data, sends one real TypeSafe/Jev request on a worker
//!   thread and is answered with the `integrations.jev.test` host event (see [`crate::jev`]);
//!   `integrations.jev.models` lists FreeLLMAPI's decision models on a worker thread and answers
//!   with the `integrations.jev.models` host event; neither reloads the snapshot.
//!   `ada.intent.classify` and `ada.starter.refine` classify a new project's intent through Jev and
//!   rewrite its starter request with the Settings model (see [`crate::intent`]); each runs on its
//!   own thread and answers with an event of the same name, correlated by `requestId`.
//!   `ada.project.spec` generates and writes `docs/spec.md` and `docs/adr/NNNN-<slug>.md` in the
//!   project folder with the project's model and answers with the `ada.project.spec` event
//!   (`{ requestId, ok, specPath, adrPath, tasks, overwritten }` or
//!   `{ requestId, error, code? }`), also on its own thread.
//!   `ada.task.plan.generate { requestId, taskId }` seeds a sectioned `todos` plan from the
//!   project's `docs/spec.md` when it has bullets, otherwise asks the task/project/global model
//!   for one JSON plan on its own thread (see [`crate::task_plan`]); it answers with the
//!   `ada.task.plan.generate` event (`{ requestId, ok, taskId, source, sections, steps }` or
//!   `{ requestId, error }`) and a fresh snapshot for the open task when it succeeds.
//!   `ada.fs.pickFolder` opens the system folder dialog on its own thread (see
//!   [`crate::fs_pick`]) and answers with the `ada.fs.pickFolder` event.
//!   `media.upload`, `media.remove`, `media.style.get|save` and `media.frame` write the project's
//!   media library, its style and its video posters (see [`crate::library::ops`]); each runs on its
//!   own thread, answers with `media.upload|remove|style|frame` and, when the library changed,
//!   sends a fresh `assets.library`.
//!   Handlers run on the engine thread and forward
//!   into a channel that the shell drains on the main thread, where the store lives. The answer to a write is the
//!   `ada.mutation` event, preceded by a fresh `ada.snapshot` when the write succeeded.
//!
//! On macOS/Windows the NSH standalone runner creates and owns the `AppView`; the shell receives
//! its channel through `AppOptions.host` at start-up. Snapshots, navigation and host events work,
//! but the runner exposes no handle back to the view, so live appearance (theme, font scale,
//! locale) and asset-root updates after new project folders require restarting ADA; those paths
//! log an explicit limitation instead of faking success (see [`NshHost::apply_look`],
//! [`NshHost::set_asset_dirs`]). On macOS the window keeps the system frame and the views hide the
//! system title bar with `titleBar` and the native traffic lights. On Windows the host declares
//! client-side chrome and the views request `currentWindow().set({ frame: "none" })` through the
//! NSH desktop API, so the native NSH `windowControl`/`windowDrag` handle minimize, maximize,
//! close and drag (no Win32 subclass lives in `ada-app`).
use std::{path::PathBuf, time::Duration};
#[cfg(target_os = "linux")]
use std::rc::Rc;

use futures_channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
use crate::platform::host::nsh::{
    AppOptions, Appearance, AssetBase, Bundle, Locale as NshLocale, set_ui_sets,
};
#[cfg(target_os = "linux")]
use crate::platform::host::nsh::{App as NshApp, AppView};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::{commands, theme};

/// The first reply the TSX must give (an `ada.state` post, sent when its root mounts). Without it
/// the shell treats the bundle as failed rather than leave a blank panel.
pub const READY_TIMEOUT: Duration = Duration::from_secs(5);

pub const NAVIGATE: &str = "ada.navigate";
pub const SNAPSHOT: &str = "ada.snapshot";
pub const FOCUS: &str = "ada.focus";
pub const MUTATION: &str = "ada.mutation";
pub const TASK_OPEN: &str = "ada.task.open";
/// The shell tells the views the panel widths (`{ leftWidth, leftCollapsed, rightWidth, rightFloating }`).
pub const LAYOUT: &str = "ada.layout";
/// The views tell the shell whether the dock is on screen (`{ dock }`): the one fact it cannot know.
const LAYOUT_REPORT: &str = "ada.layout.report";

pub(crate) fn dock_report(data: &Value) -> Event {
    Event::Dock(
        data.get("dock").and_then(Value::as_bool).unwrap_or(false),
        data.get("open").and_then(Value::as_bool),
    )
}
const STATE: &str = "ada.state";
const REFRESH: &str = "ada.refresh";

/// What the TSX reports with `ada.state` (matches `StateReport` in `views/types.ts`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub screen: String,
    pub lang: String,
    pub project_name: Option<String>,
    pub task_title: Option<String>,
    pub visible_assets: usize,
    pub total_assets: usize,
    /// The task the chat screen is showing. Absent or null leaves the shell's last id alone.
    #[serde(default)]
    pub open_task_id: Option<String>,
}

/// Everything the engine thread can tell the shell.
pub enum Event {
    Probe(&'static str),
    ProbeReply {
        name: &'static str,
        data: Value,
    },
    State(Report),
    Refresh,
    /// A background reload finished; the shell applies it and sends the snapshot.
    Reloaded(Box<crate::data::ReloadOutcome>),
    /// A background provider model/metadata refresh finished; the shell reloads the cache and
    /// sends a fresh snapshot.
    ProviderModels,
    /// A background local CLI route probe finished (booleans only, never command output).
    CliSessions(crate::providers::CliSessions),
    EngineLifecycle,
    Library(Value),
    /// `media.url`: the file behind one library id (see [`crate::library`]).
    MediaUrl(Value),
    /// `media.bytes`: the bytes behind one library id, as base64 (see [`crate::library`]).
    MediaBytes(Value),
    /// `ada.layout.report`: dock visibility and optional restored open state.
    Dock(bool, Option<bool>),
    /// `ada.task.open`: load one task's messages into the next snapshot.
    OpenTask(Value),
    /// `ada.task.close`: release the open task's project lock and refresh the snapshot.
    CloseTask(Value),
    /// `ada.task.history`: send the page of events before the oldest one the views hold.
    TaskHistory(Value),
    /// `ada.task.plan.generate`: seed or generate a sectioned plan (see [`crate::task_plan`]).
    TaskPlanGenerate(Value),
    NeedsBoard(nsh_engine::HostCall),
    /// `ada.fs.openPath` or `ada.fs.revealPath` and its data (see [`crate::fs_open`]).
    FsOpen {
        action: &'static str,
        data: Value,
    },
    /// `ada.fs.pickSave`, `ada.fs.pickFile`, `ada.fs.pickFolder`, `ada.fs.writeText` or
    /// `ada.fs.readText` and its data (see [`crate::fs_pick`]).
    FsPick {
        action: &'static str,
        data: Value,
    },
    /// `media.upload|remove|style.get|style.save|frame` and its data (see
    /// [`crate::library::ops`]).
    MediaOp {
        action: &'static str,
        data: Value,
    },
    /// `ada.intent.classify`, `ada.starter.refine` or `ada.project.spec` and its data (see
    /// [`crate::intent`]).
    Intent {
        action: &'static str,
        data: Value,
    },
    /// `ada.task.attachment.save` and its data (see [`crate::fs_pick`]).
    TaskAttachmentSave(Value),
    /// `ada.pdf.export` and its data (see [`crate::pdf`]).
    PdfExport(Value),
    /// `ada.media.exportUiKit` and its data (see [`crate::media::kit`]).
    MediaExportUiKit(Value),
    /// `ada.shell.openUrl` and its data (see [`crate::open_url`]).
    ShellUrl(Value),
    /// A Linux AppImage update was installed; start this AppImage on restart and quit cleanly.
    AppImageRestart(std::path::PathBuf),
    ExamplesBytes(Value),
    PromptRefine(Value),
    RecapGenerate(Value),
    Chat {
        name: &'static str,
        data: Value,
    },
    PipelineGate(crate::pipeline::GateFinished),
    /// A terminal event (`ada.terminal.*`) to forward to the views.
    Terminal {
        name: &'static str,
        data: Value,
    },
    /// A write the views asked for: the post name and its data, parsed by the shell.
    Mutation {
        action: &'static str,
        data: Value,
    },
    /// `ada.chat.view.tool`: a program asks for `task_snapshot` or `project_tasks` and the shell
    /// answers from the snapshot it already holds (see [`crate::view_tools`]).
    ViewTool(Value),
    /// `ada.settings.import`: the shell opens the JSON file dialog on a worker thread.
    SettingsImport,
    /// The import dialog ended: the document it read, `Ok(None)` when the person cancelled, or why
    /// it could not read one (no portal, unreadable file, invalid JSON).
    SettingsImported(Result<Option<Value>, commands::CommandError>),
    /// `ada.settings.export`: the shell opens the JSON save dialog on a worker thread.
    SettingsExport,
    /// The export dialog ended with the `ada.settings.exported` reply payload.
    SettingsExported(Value),
    /// `ada.window.minimize|toggle_maximize|close|drag` (see [`crate::window`]).
    Window(crate::window::Command),
    /// A dock request: `ada.panel.state`, `ada.panel.notes` or `ada.panel.work` and its data.
    Panel {
        action: &'static str,
        data: Value,
    },
    /// A plugin panel post: `plugin.panel.content|data|config|context|tool|messages|open` and
    /// `plugin.panel.vnc.start|stop`, with its data (see [`crate::plugins::panel`]). Answered with
    /// the `plugin.panel.reply` host event from a worker thread.
    PluginPanel {
        action: &'static str,
        data: Value,
    },
    /// A Plugins page post: `plugins.list|install.folder|registry.search|install.registry|update|
    /// enable|remove|test|logs|usage|config` and its data (see [`crate::plugins::page`]). Answered
    /// with the `plugins.reply` host event from a worker thread.
    PluginPage {
        action: &'static str,
        data: Value,
    },
    /// A Plugins page reply from its worker thread: the JSON body and whether the post changed the
    /// store. The shell forwards it as `plugins.reply` and, when the store changed, re-reads the
    /// installed list and sends the `plugins` event.
    PluginPageReply {
        value: Value,
        changed: bool,
    },
    /// A plugin settings server post: `plugins.server.start|stop|status` and its data (see
    /// [`crate::plugins::server`]). Answered with the `plugins.reply` host event from a worker
    /// thread; no post changes the store.
    PluginServer {
        action: &'static str,
        data: Value,
    },
    /// `ada.sessions.prune.preview` or `ada.sessions.prune` and its data (see [`crate::sessions`]).
    Sessions {
        action: &'static str,
        data: Value,
    },
    /// `ada.glyphs.catalog`: return the cached models.dev logo map at once and refresh it in the
    /// background when stale (see [`crate::brand_glyphs`]).
    BrandGlyphs(Value),
    /// A Render panel command and its data.
    Render {
        action: &'static str,
        data: Value,
    },
    /// A Game panel command and its data.
    Game {
        action: &'static str,
        data: Value,
    },
    GameFinished {
        project_id: String,
        result: Result<Option<std::path::PathBuf>, String>,
    },
    /// A Generate panel command: `generate.request|start|cancel|workflows` and its data.
    Generate {
        action: &'static str,
        data: Value,
    },
    /// A Sculta command: `sculta.status|start|cancel|install|verify` and its data (see
    /// [`crate::sculta`]).
    Sculta {
        action: &'static str,
        data: Value,
    },
    /// A Settings → Assets command: `assets.gpu.status|release` or `assets.engine.test` and its
    /// data (see [`crate::assets`]).
    Assets {
        action: &'static str,
        data: Value,
    },
    /// A Settings → Assets reply, sent from its worker thread under the command's own event name.
    AssetsReply {
        name: &'static str,
        data: Value,
    },
    /// `assets.recipe` or `assets.slice.set` and its data (see [`crate::recipe`]).
    Recipe {
        action: &'static str,
        data: Value,
    },
    /// The startup read-only Docker probe ended; sent by its worker thread.
    Docker(crate::workspace::DockerStatus),
    /// `builder.backend.status|configure` and its data (see [`crate::builder::backend`]).
    BackendCommand {
        action: &'static str,
        data: Value,
    },
    /// An AI backend check or configure ended; sent by its worker thread.
    Backend(crate::builder::backend::Status),
    /// `builder.start|cancel|runs` and its data (see [`crate::builder::runs`]).
    RunCommand {
        action: &'static str,
        data: Value,
    },
    /// `builder.play` and its data (see [`crate::builder::play`]).
    BuilderPlay(Value),
    /// `builder.media.import` and its data (see [`crate::builder::media`]).
    MediaImport(Value),
    /// An import ended or was refused; sent by a worker thread.
    MediaImportReply(Value),
    /// A Play ended or was refused; sent by its worker thread.
    PlayReply(crate::builder::play::Reply),
    /// A run changed or a run command was refused; sent by a worker thread.
    Run(crate::builder::runs::Update),
    /// `ada.errand.list|save|start|stop|restart|delete|log` and its data (see
    /// [`crate::errands`]).
    Errands {
        action: &'static str,
        data: Value,
    },
    /// `quality.metrics` and its data (see [`crate::quality`]).
    QualityMetrics(Value),
    /// `pipeline.selfcheck` and its data (see [`crate::pipeline`]).
    PipelineSelfCheck(Value),
    /// A `pipeline.selfcheck` structured report or error from its worker thread.
    PipelineSelfCheckReply(Value),
    /// `integrations.check`: probe one integration (see [`crate::integrations`]).
    IntegrationCheck(Value),
    /// `integrations.action`: run one integration action on a worker thread.
    IntegrationAction(Value),
    /// An integration check ended; sent by its worker thread.
    Integration {
        id: crate::integrations::Id,
        check: crate::integrations::Check,
    },
    /// An integration action ended; sent by its worker thread.
    IntegrationActionResult(crate::integrations::ActionReply),
    /// `integrations.jev.test`: probe TypeSafe/Jev (see [`crate::jev`]). The post carries no data.
    JevTest,
    /// `integrations.jev.models`: list decision models (`{ provider? }`).
    JevModels(Value),
    /// A Jev probe ended; sent by its worker thread.
    JevStatus(crate::jev::Status),
    /// A decision model list ended; sent by its worker thread.
    JevModelsReply(Value),
    /// A wave 4 post (`ada.local.*`, `ada.runtime.*`, `plugins.trace.list`…)
    /// and its data (see [`crate::wave4`]).
    Wave4 {
        action: &'static str,
        data: Value,
    },
    /// The startup platform/engine/toolchain/agent/REA detection ended; sent by its worker
    /// thread. The shell stores it and resends the snapshot carrying `snapshot.detection`.
    Detection(crate::detection::Detection),
    /// `ada.detection.refresh`: re-probe detection on a worker thread and emit a fresh event.
    DetectionRefresh {
        action: &'static str,
        data: Value,
    },
    /// The host should refresh the local game-asset tool detection (native Sculta status + a
    /// coalesced bounded Blender probe) for prompts and the snapshot.
    GameAssetsRefresh,
    /// A Blender presence probe ended; sent by its worker thread.
    GameAssetsBlender(crate::runtime_env::BlenderGameAsset),
}

/// Development override: `ADA_NSH_BUNDLE` points at a bundle on disk. It exists only in debug
/// builds; a release build ignores it (and logs it) and uses the bundle embedded at compile time.
pub fn bundle_path() -> Option<PathBuf> {
    crate::overrides::debug_only_env("ADA_NSH_BUNDLE").map(PathBuf::from)
}

/// Supported saved interface language codes.
const SUPPORTED_LANGUAGES: [&str; 14] = [
    "en", "es", "ca", "fr", "pt", "de", "it", "zh", "ja", "ko", "ar", "uk", "ru", "hi",
];

/// The language the views start in. A supported saved interface language wins; `system` follows
/// `ADA_LOCALE` first, then the OS locale, and falls back to English when unknown.
pub fn start_locale(language: &str) -> String {
    resolve_start_locale(
        language,
        std::env::var("ADA_LOCALE").ok().as_deref(),
        sys_locale::get_locale().as_deref(),
    )
    .to_owned()
}

/// Pure resolution: explicit saved language > `ADA_LOCALE` > OS locale > `en`.
fn resolve_start_locale(
    language: &str,
    override_locale: Option<&str>,
    system_locale: Option<&str>,
) -> &'static str {
    if language != "system" {
        return supported_language(language).unwrap_or("en");
    }
    override_locale
        .and_then(map_locale_tag)
        .or_else(|| system_locale.and_then(map_locale_tag))
        .unwrap_or("en")
}

/// Exact match of a saved language code against the supported set.
fn supported_language(tag: &str) -> Option<&'static str> {
    SUPPORTED_LANGUAGES
        .iter()
        .copied()
        .find(|code| *code == tag)
}

/// Maps an OS or override locale tag to a supported code by language prefix:
/// `es-ES`, `es_ES.UTF-8` and `es-MX` -> `es`.
fn map_locale_tag(tag: &str) -> Option<&'static str> {
    let prefix = tag
        .split(['-', '_', '.'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    SUPPORTED_LANGUAGES
        .iter()
        .copied()
        .find(|code| *code == prefix)
}

/// Maps a locale tag to the BCP 47 tag NSH expects.
fn nsh_locale(tag: &str) -> Option<NshLocale> {
    NshLocale::parse(match tag {
        "es" => "es-ES",
        "ca" => "ca-ES",
        "fr" => "fr-FR",
        "pt" => "pt-BR",
        "de" => "de-DE",
        "it" => "it-IT",
        "zh" => "zh-CN",
        "ja" => "ja-JP",
        "ko" => "ko-KR",
        "ar" => "ar",
        "uk" => "uk-UA",
        "ru" => "ru-RU",
        "hi" => "hi-IN",
        _ => "en-US",
    })
}

pub fn asset_dirs(data_dir: &std::path::Path, projects: &[ada_domain::Project]) -> Vec<PathBuf> {
    let mut dirs = vec![data_dir.to_path_buf()];
    for project in projects {
        let folder = project.folder.trim();
        if !folder.is_empty() {
            let path = PathBuf::from(folder);
            if !dirs.contains(&path) {
                dirs.push(path);
            }
        }
    }
    dirs
}

pub(crate) fn app_options(look: &theme::Look, asset_base: Option<AssetBase>) -> AppOptions {
    #[allow(unused_mut)]
    let mut options = AppOptions {
        title: "ADA".into(),
        app_id: "dev.ada.views".into(),
        appearance: appearance_of(look),
        asset_base,
        ..Default::default()
    };
    #[cfg(target_os = "windows")]
    {
        // NSH's own Windows single-instance mutex/WM_COPYDATA path is deliberately off: it is
        // keyed by the app id rather than the data directory and window messages do not cross
        // integrity levels (UIPI), so it cannot coordinate an elevated and a filtered launch.
        // ADA's `crate::instance` channel forwards `open`/`quit` per data directory and across
        // elevation; enabling both would create a second, conflicting single-instance mechanism.
        // Only Windows AppOptions has this field (`nsh-platform-macos` does not declare it).
        options.single_instance = false;
    }
    #[cfg(not(target_os = "linux"))]
    {
        // The standalone runner creates the native window from these options; Linux embeds the
        // AppView in its own GTK window and keeps its previous defaults. The Windows `AppOptions`
        // exposes no `frame` field: its views request `frame: "none"` through the NSH desktop API.
        options.size = crate::window::default_size();
    }
    options
}

fn appearance_of(look: &theme::Look) -> Appearance {
    if look.palette.dark {
        Appearance::Dark
    } else {
        Appearance::Light
    }
}

pub struct NshHost {
    #[cfg(target_os = "linux")]
    pub view: Rc<AppView>,
    /// The NSH host channel; on macOS/Windows this is the only handle to the view owned by the
    /// standalone runner.
    channel: nsh_engine::HostChannel,
    /// Lets a worker thread hand the shell an event (the Generate jobs report this way).
    pub events: UnboundedSender<Event>,
    chat: std::sync::Arc<crate::chat::ChatHost>,
    pub(crate) terminal: std::sync::Arc<crate::terminal::TerminalHost>,
    /// SHA-256 of the last snapshot sent without its `revision` field. Comparing a digest keeps
    /// deduplication from cloning or keeping the whole JSON document.
    last_snapshot: std::cell::RefCell<[u8; 32]>,
    last_layout: std::cell::RefCell<Option<String>>,
}

fn post_chat(
    chat: &crate::chat::ChatHost,
    events: UnboundedSender<Event>,
    action: &'static str,
    data: Value,
) {
    chat.post(action, data, move |name, data| {
        let event = match name {
            Some(name) => Event::Chat { name, data },
            None => Event::Refresh,
        };
        let _ = events.unbounded_send(event);
    });
}

impl NshHost {
    pub(crate) fn start_task(&self, task: &ada_domain::Task) {
        post_chat(&self.chat, self.events.clone(), crate::chat::SEND, serde_json::json!({
            "taskId": task.id, "text": task.request,
        }));
    }

    /// Creates the view, hands it the first snapshot and loads the bundle. The `Err` is shown to
    /// the person; the receiver still exists so the shell has one code path.
    pub fn start(
        snapshot: Value,
        chat: crate::chat::ChatHost,
        screen: &str,
    ) -> (Result<Self, String>, UnboundedReceiver<Event>) {
        let (tx, rx) = unbounded();
        (
            Self::start_on_channel(snapshot, chat, screen, tx),
            rx,
        )
    }

    /// Keeps the channel of in-progress jobs when rebuilding only the views.
    pub fn start_on_channel(
        snapshot: Value,
        chat: crate::chat::ChatHost,
        screen: &str,
        tx: UnboundedSender<Event>,
    ) -> Result<Self, String> {
        ensure_ui_sets();
        crate::notify::set_sink(tx.clone());
        let last_snapshot = snapshot_digest(&snapshot);
        let terminal = std::sync::Arc::new(crate::terminal::TerminalHost::new(
            chat.database_path().to_owned(),
        ));
        let chat = std::sync::Arc::new(chat);
        let look = theme::Look::from_startup_settings(&snapshot["settings"]);
        let locale = start_locale(&look.language);
        #[cfg(target_os = "linux")]
        let (view, channel) = {
            let data_dir = snapshot["dataDir"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from);
            let initial_asset_base = data_dir
                .as_ref()
                .map(|dir| AssetBase::Directories(vec![dir.clone()]));
            let view = AppView::new(app_options(&look, initial_asset_base));
            if let Some(dir) = &data_dir {
                let mut dirs = vec![dir.clone()];
                if let Some(projects) = snapshot["projects"].as_array() {
                    for project in projects {
                        if let Some(folder) = project["folder"]
                            .as_str()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            let path = PathBuf::from(folder);
                            if !dirs.contains(&path) {
                                dirs.push(path);
                            }
                        }
                    }
                }
                view.set_asset_base(Some(AssetBase::Directories(dirs)));
            }
            if let Err(error) = view.set_theme_overrides(Some(&theme::nsh_theme_json(&look))) {
                eprintln!("nsh-error: theme: {error:?}");
            }
            view.set_font_scale(Some(look.font_scale()));
            view.set_locale(nsh_locale(&locale));
            let channel = view.host();
            (view, channel)
        };
        #[cfg(not(target_os = "linux"))]
        let channel = {
            // The standalone runner creates the AppView and takes this channel from AppOptions;
            // the initial asset base, appearance and locale ride on AppOptions too.
            let _ = &look;
            nsh_engine::HostChannel::new()
        };
            channel.handle(crate::debug::COMMAND, crate::debug::handle);
            let mut params = Map::new();
            params.insert("snapshot".into(), snapshot);
            params.insert("screen".into(), json!(screen));
            params.insert("locale".into(), json!(locale));
            params.insert("terminalTrace".into(), json!(std::env::var_os("ADA_TERMINAL_TRACE").is_some()));
            channel.set_params(params);
            let states = tx.clone();
            channel.handle(STATE, move |call| {
                match serde_json::from_value(call.data().clone()) {
                    Ok(report) => {
                        let _ = states.unbounded_send(Event::State(report));
                    }
                    Err(error) => eprintln!("nsh-error: malformed {STATE} post: {error}"),
                }
            });
            let docks = tx.clone();
            channel.handle(LAYOUT_REPORT, move |call| {
                let _ = docks.unbounded_send(dock_report(call.data()));
            });
            let refreshes: UnboundedSender<Event> = tx.clone();
            let library = tx.clone();
            channel.handle(crate::library::COMMAND, move |call| {
                let _ = library.unbounded_send(Event::Library(call.data().clone()));
            });
            let media_url = tx.clone();
            channel.handle(crate::library::URL, move |call| {
                let _ = media_url.unbounded_send(Event::MediaUrl(call.data().clone()));
            });
            let media_bytes = tx.clone();
            channel.handle(crate::library::BYTES, move |call| {
                let _ = media_bytes.unbounded_send(Event::MediaBytes(call.data().clone()));
            });
            for action in crate::recipe::COMMANDS {
                let recipes = tx.clone();
                channel.handle(action, move |call| {
                    let _ = recipes.unbounded_send(Event::Recipe {
                        action,
                        data: call.data().clone(),
                    });
                });
            }
            for action in [
                crate::probes::SYSTEM,
                crate::probes::USAGE,
                crate::quota::PROBE,
            ] {
                let probes = tx.clone();
                channel.handle(action, move |_| {
                    let _ = probes.unbounded_send(Event::Probe(action));
                });
            }
            channel.handle(REFRESH, move |_| {
                let _ = refreshes.unbounded_send(Event::Refresh);
            });
            let opens = tx.clone();
            channel.handle(TASK_OPEN, move |call| {
                let _ = opens.unbounded_send(Event::OpenTask(call.data().clone()));
            });
            let closes = tx.clone();
            channel.handle(commands::TASK_CLOSE, move |call| {
                let _ = closes.unbounded_send(Event::CloseTask(call.data().clone()));
            });
            let view_tools = tx.clone();
            channel.handle(crate::view_tools::QUERY, move |call| {
                let _ = view_tools.unbounded_send(Event::ViewTool(call.data().clone()));
            });
            let quality = tx.clone();
            channel.handle(crate::quality::COMMAND, move |call| {
                let _ = quality.unbounded_send(Event::QualityMetrics(call.data().clone()));
            });
            let selfcheck = tx.clone();
            channel.handle(crate::pipeline::SELF_CHECK_COMMAND, move |call| {
                let _ = selfcheck.unbounded_send(Event::PipelineSelfCheck(call.data().clone()));
            });
            let histories = tx.clone();
            channel.handle(crate::task_history::COMMAND, move |call| {
                let _ = histories.unbounded_send(Event::TaskHistory(call.data().clone()));
            });
            let boards = tx.clone();
            channel.handle(crate::board::NEEDS_BOARD, move |call| {
                if !call.is_post() {
                    let _ = boards.unbounded_send(Event::NeedsBoard(call));
                }
            });
            for action in crate::fs_open::COMMANDS {
                let opens = tx.clone();
                channel.handle(action, move |call| {
                    let _ = opens.unbounded_send(Event::FsOpen {
                        action,
                        data: call.data().clone(),
                    });
                });
            }
            let plan = tx.clone();
            channel.handle(crate::task_plan::COMMAND, move |call| {
                let _ = plan.unbounded_send(Event::TaskPlanGenerate(call.data().clone()));
            });
            let prompts = tx.clone();
            let recaps = tx.clone();
            channel.handle(crate::recap::COMMAND, move |call| {
                let _ = recaps.unbounded_send(Event::RecapGenerate(call.data().clone()));
            });
            channel.handle(crate::prompt::COMMAND, move |call| {
                let _ = prompts.unbounded_send(Event::PromptRefine(call.data().clone()));
            });
            let bytes = tx.clone();
            channel.handle(crate::examples_bytes::COMMAND, move |call| {
                let _ = bytes.unbounded_send(Event::ExamplesBytes(call.data().clone()));
            });
            for action in crate::fs_pick::COMMANDS {
                let picks = tx.clone();
                channel.handle(action, move |call| {
                    let _ = picks.unbounded_send(Event::FsPick {
                        action,
                        data: call.data().clone(),
                    });
                });
            }
            {
                let picks = tx.clone();
                channel.handle(crate::fs_pick::PICK_FOLDER, move |call| {
                    let _ = picks.unbounded_send(Event::FsPick {
                        action: crate::fs_pick::PICK_FOLDER,
                        data: call.data().clone(),
                    });
                });
            }
            for action in crate::library::ops::COMMANDS {
                let ops = tx.clone();
                channel.handle(action, move |call| {
                    let _ = ops.unbounded_send(Event::MediaOp {
                        action,
                        data: call.data().clone(),
                    });
                });
            }
            for action in crate::intent::COMMANDS {
                let intents = tx.clone();
                channel.handle(action, move |call| {
                    let _ = intents.unbounded_send(Event::Intent {
                        action,
                        data: call.data().clone(),
                    });
                });
            }
            {
                let attachments = tx.clone();
                channel.handle(crate::fs_pick::TASK_ATTACHMENT_SAVE, move |call| {
                    let _ = attachments
                        .unbounded_send(Event::TaskAttachmentSave(call.data().clone()));
                });
            }
            {
                let pdf = tx.clone();
                channel.handle(crate::pdf::COMMAND, move |call| {
                    let _ = pdf.unbounded_send(Event::PdfExport(call.data().clone()));
                });
            }
            {
                let ui_kit = tx.clone();
                channel.handle(crate::media::kit::COMMAND, move |call| {
                    let _ = ui_kit.unbounded_send(Event::MediaExportUiKit(call.data().clone()));
                });
            }
            let links = tx.clone();
            channel.handle(crate::open_url::OPEN_URL, move |call| {
                let _ = links.unbounded_send(Event::ShellUrl(call.data().clone()));
            });
            channel.handle(
                crate::appimage_update::AVAILABLE,
                crate::appimage_update::spawn_availability,
            );
            {
                let events = tx.clone();
                channel.handle(crate::appimage_update::INSTALL, move |call| {
                    let events = events.clone();
                    crate::appimage_update::spawn_install(call, move |target| {
                        let _ = events.unbounded_send(Event::AppImageRestart(target));
                    });
                });
            }
            for action in [
                commands::PROJECT_CREATE,
                commands::PROJECT_SAVE,
                commands::PROJECT_DELETE,
                commands::PROJECT_REORDER,
                commands::PROJECT_IDENTITY,
                commands::TASK_CREATE,
                commands::TASK_SAVE,
                commands::TASK_DELETE,
                commands::TASK_CANCEL,
                commands::TASK_RETRY,
                commands::TASK_EXPORT,
                crate::pipeline::START,
                crate::pipeline::ADVANCE,
                crate::providers::KEY_SET,
                crate::providers::KEY_CLEAR,
                crate::providers::PROVIDER_SET,
                crate::providers::SECRET_SET,
                crate::providers::SECRET_CLEAR,
                crate::settings::SETTINGS_SAVE,
                crate::settings::SETTINGS_RESET,
                crate::setup::SETUP_COMPLETE,
                crate::message_context::COMMAND,
            ] {
                let writes = tx.clone();
                channel.handle(action, move |call| {
                    let _ = writes.unbounded_send(Event::Mutation {
                        action,
                        data: call.data().clone(),
                    });
                });
            }
            {
                let imports = tx.clone();
                channel.handle(crate::settings::SETTINGS_IMPORT, move |_| {
                    let _ = imports.unbounded_send(Event::SettingsImport);
                });
            }
            {
                let exports = tx.clone();
                channel.handle(crate::settings::SETTINGS_EXPORT, move |_| {
                    let _ = exports.unbounded_send(Event::SettingsExport);
                });
            }
            for action in crate::window::COMMANDS {
                let windows = tx.clone();
                channel.handle(action, move |_| {
                    if let Some(command) = crate::window::Command::parse(action) {
                        let _ = windows.unbounded_send(Event::Window(command));
                    }
                });
            }
            for action in [crate::panel::STATE, crate::panel::NOTES, crate::panel::WORK] {
                let panels = tx.clone();
                channel.handle(action, move |call| {
                    let _ = panels.unbounded_send(Event::Panel {
                        action,
                        data: call.data().clone(),
                    });
                });
            }
            for action in crate::plugins::panel::COMMANDS {
                let panels = tx.clone();
                channel.handle(action, move |call| {
                    let _ = panels.unbounded_send(Event::PluginPanel {
                        action,
                        data: call.data().clone(),
                    });
                });
            }
            for action in crate::plugins::page::COMMANDS {
                let pages = tx.clone();
                channel.handle(action, move |call| {
                    let _ = pages.unbounded_send(Event::PluginPage {
                        action,
                        data: call.data().clone(),
                    });
                });
            }
            for action in crate::plugins::server::COMMANDS {
                let servers = tx.clone();
                channel.handle(action, move |call| {
                    let _ = servers.unbounded_send(Event::PluginServer {
                        action,
                        data: call.data().clone(),
                    });
                });
            }
            for action in [crate::sessions::PREVIEW, crate::sessions::PRUNE] {
                let sessions = tx.clone();
                channel.handle(action, move |call| {
                    let _ = sessions.unbounded_send(Event::Sessions {
                        action,
                        data: call.data().clone(),
                    });
                });
            }
            let glyphs = tx.clone();
            channel.handle(crate::brand_glyphs::COMMAND, move |call| {
                let _ = glyphs.unbounded_send(Event::BrandGlyphs(call.data().clone()));
            });
            for &action in crate::media::COMMANDS {
                let generate = tx.clone();
                channel.handle(action, move |call| {
                    let _ = generate.unbounded_send(Event::Generate {
                        action,
                        data: call.data().clone(),
                    });
                });
            }
            for action in crate::sculta::COMMANDS {
                let sculta = tx.clone();
                channel.handle(action, move |call| {
                    let _ = sculta.unbounded_send(Event::Sculta {
                        action,
                        data: call.data().clone(),
                    });
                });
            }
            for action in crate::render::COMMANDS {
                let render = tx.clone();
                channel.handle(action, move |call| {
                    let _ = render.unbounded_send(Event::Render {
                        action,
                        data: call.data().clone(),
                    });
                });
            }
            for action in crate::game::COMMANDS {
                let game = tx.clone();
                channel.handle(action, move |call| {
                    let _ = game.unbounded_send(Event::Game {
                        action,
                        data: call.data().clone(),
                    });
                });
            }
            for action in crate::assets::COMMANDS {
                let assets = tx.clone();
                channel.handle(action, move |call| {
                    let _ = assets.unbounded_send(Event::Assets {
                        action,
                        data: call.data().clone(),
                    });
                });
            }
            for action in crate::builder::backend::COMMANDS {
                let backend = tx.clone();
                channel.handle(action, move |call| {
                    let _ = backend.unbounded_send(Event::BackendCommand {
                        action,
                        data: call.data().clone(),
                    });
                });
            }
            for action in crate::builder::runs::COMMANDS {
                let runs = tx.clone();
                channel.handle(action, move |call| {
                    let _ = runs.unbounded_send(Event::RunCommand {
                        action,
                        data: call.data().clone(),
                    });
                });
            }
            for action in crate::builder::play::COMMANDS {
                let plays = tx.clone();
                channel.handle(action, move |call| {
                    let _ = plays.unbounded_send(Event::BuilderPlay(call.data().clone()));
                });
            }
            for action in crate::errands::COMMANDS {
                let errands = tx.clone();
                channel.handle(action, move |call| {
                    let _ = errands.unbounded_send(Event::Errands {
                        action,
                        data: call.data().clone(),
                    });
                });
            }
            for action in crate::builder::media::COMMANDS {
                let imports = tx.clone();
                channel.handle(action, move |call| {
                    let _ = imports.unbounded_send(Event::MediaImport(call.data().clone()));
                });
            }
            for action in crate::integrations::COMMANDS {
                let integrations = tx.clone();
                channel.handle(action, move |call| {
                    let event = if action == crate::integrations::ACTION {
                        Event::IntegrationAction(call.data().clone())
                    } else {
                        Event::IntegrationCheck(call.data().clone())
                    };
                    let _ = integrations.unbounded_send(event);
                });
            }
            for action in crate::wave4::commands() {
                let wave4 = tx.clone();
                channel.handle(action, move |call| {
                    let _ = wave4.unbounded_send(Event::Wave4 {
                        action,
                        data: call.data().clone(),
                    });
                });
            }
            for action in crate::detection::COMMANDS {
                let detection = tx.clone();
                channel.handle(action, move |call| {
                    let _ = detection.unbounded_send(Event::DetectionRefresh {
                        action,
                        data: call.data().clone(),
                    });
                });
            }
            for action in crate::jev::COMMANDS {
                let jev = tx.clone();
                channel.handle(action, move |call| {
                    let event = if action == crate::jev::TEST {
                        Event::JevTest
                    } else {
                        Event::JevModels(call.data().clone())
                    };
                    let _ = jev.unbounded_send(event);
                });
            }
            for action in [
                crate::chat::SEND,
                crate::chat::CONTINUE,
                crate::chat::CANCEL,
                crate::chat::APPROVAL_RESOLVE,
                crate::chat::PERMISSIONS_CLEAR,
                crate::chat::QUESTION_ANSWER,
                crate::chat::REFUSAL_ANSWER,
                crate::chat::PATCH_DECIDE,
            ] {
                let chat = chat.clone();
                let events = tx.clone();
                channel.handle(action, move |call| {
                    post_chat(&chat, events.clone(), action, call.data().clone());
                });
            }
            for action in [
                crate::terminal::INPUT,
                crate::terminal::STOP,
                crate::terminal::RESIZE,
                crate::terminal::CLEAR,
                crate::terminal::RECT,
            ] {
                let terminal = terminal.clone();
                let events = tx.clone();
                channel.handle(action, move |call| {
                    let events = events.clone();
                    crate::terminal::trace(&format!("views->host begin {action}"));
                    terminal.post(
                        action,
                        call.data().clone(),
                        std::sync::Arc::new(move |name, data| {
                            let _ = events.unbounded_send(Event::Terminal { name, data });
                        }),
                    );
                    crate::terminal::trace(&format!("views->host end {action}"));
                });
            }
            channel.handle("ada.terminal.trace", |call| {
                if let Some(stage) = call.data()["stage"].as_str() {
                    crate::terminal::trace(stage);
                }
            });
            {
                let events = tx.clone();
                channel.handle(crate::terminal::START, move |call| {
                    crate::terminal::trace("views->queue ada.terminal.start");
                    let _ = events.unbounded_send(Event::Terminal {
                        name: crate::terminal::START,
                        data: call.data().clone(),
                    });
                });
            }
        #[cfg(target_os = "linux")]
        let result = load_bundle(&view);
        #[cfg(not(target_os = "linux"))]
        let result: Result<(), String> = Ok(());
        let host = Self {
            #[cfg(target_os = "linux")]
            view,
            channel,
            events: tx,
            chat,
            terminal,
            last_snapshot: std::cell::RefCell::new(last_snapshot),
            last_layout: std::cell::RefCell::new(None),
        };
        result.map(|()| host)
    }

    /// A clone of the NSH host channel, used by the standalone runner on macOS/Windows.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub(crate) fn host_channel(&self) -> nsh_engine::HostChannel {
        self.channel.clone()
    }

    /// Applies a saved task `permissionMode` to the turn and approval broker the host owns
    /// (`ada.task.save` -> `commands::save_task` -> this notification).
    pub(crate) fn permission_mode_changed(
        &self,
        task_id: &ada_domain::TaskId,
        mode: ada_domain::PermissionMode,
    ) {
        self.chat.permission_mode_changed(task_id, mode);
    }

    /// Updates `asset:/` directory roots (`data_dir` followed by each project's folder).
    pub fn set_asset_dirs(&self, data_dir: &std::path::Path, projects: &[ada_domain::Project]) {
        #[cfg(target_os = "linux")]
        {
            self.view
                .set_asset_base(Some(AssetBase::Directories(asset_dirs(data_dir, projects))));
        }
        #[cfg(not(target_os = "linux"))]
        {
            static ONCE: std::sync::Once = std::sync::Once::new();
            let _ = (data_dir, projects);
            ONCE.call_once(|| {
                eprintln!(
                    "ADA: live asset roots are unavailable on macOS/Windows (the NSH standalone runner owns the AppView); restart ADA to pick up new project folders"
                );
            });
        }
    }

    /// Gives the running views the Appearance settings at once: theme tokens (palette, radius,
    /// monospace family), root font scale and locale.
    pub fn apply_look(&self, look: &theme::Look) {
        #[cfg(target_os = "linux")]
        {
            let locale = start_locale(&look.language);
            if let Err(error) = self
                .view
                .set_theme_overrides(Some(&theme::nsh_theme_json(look)))
            {
                eprintln!("nsh-error: theme: {error:?}");
            }
            self.view.set_font_scale(Some(look.font_scale()));
            self.view.set_locale(nsh_locale(&locale));
        }
        #[cfg(not(target_os = "linux"))]
        {
            static ONCE: std::sync::Once = std::sync::Once::new();
            let _ = look;
            ONCE.call_once(|| {
                eprintln!(
                    "ADA: live appearance (theme, font scale, locale) is unavailable on macOS/Windows (the NSH standalone runner owns the AppView); restart ADA to apply it"
                );
            });
        }
    }

    /// Stops the NSH view. On macOS/Windows the standalone runner owns the view and stops it when
    /// its window loop ends.
    pub fn stop_view(&self) {
        #[cfg(target_os = "linux")]
        self.view.stop();
        #[cfg(not(target_os = "linux"))]
        {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| {
                eprintln!(
                    "ADA: the NSH view is owned by the standalone runner on macOS/Windows and stops when the window closes"
                );
            });
        }
    }

    /// Kills every shell of the Terminal panel (app exit, fall back to the native screens).
    pub fn stop_terminals(&self) {
        self.terminal.stop_all();
    }

    /// Sends `data` to the app as host event `name` (`host.on(name, …)` in TSX). Returns whether
    /// the event was delivered (a snapshot identical to the last visible one is not sent).
    pub fn send(&self, name: &str, data: Value) -> bool {
        let mut snapshot_digest_to_send = None;
        let layout_text = if name == LAYOUT {
            Some(data.to_string())
        } else {
            None
        };
        if name == SNAPSHOT {
            // Compare a digest of the document without `revision` (refresh metadata, not visible
            // data). Hashing the fields in place avoids cloning or retaining the whole JSON value.
            let digest = snapshot_digest(&data);
            if *self.last_snapshot.borrow() == digest {
                return false;
            }
            snapshot_digest_to_send = Some(digest);
        } else if name == LAYOUT
            && self.last_layout.borrow().as_ref() == layout_text.as_ref()
        {
            return false;
        }
        if name.starts_with("ada.terminal.") { crate::terminal::trace(&format!("host->views begin {name}")); }
        crate::debug::outgoing(name, &data);
        let delivered = if let Err(error) = self.channel.send(name, data) {
            crate::debug::event(
                crate::debug::Subsystem::Views,
                crate::debug::Level::Error,
                crate::debug::Event::DeliveryFailed,
            );
            eprintln!("nsh-error: cannot send {name}: {error}");
            false
        } else if let Some(digest) = snapshot_digest_to_send {
            *self.last_snapshot.borrow_mut() = digest;
            true
        } else if let Some(text) = layout_text {
            *self.last_layout.borrow_mut() = Some(text);
            true
        } else {
            true
        };
        if name.starts_with("ada.terminal.") { crate::terminal::trace(&format!("host->views end {name}")); }
        delivered
    }
}

/// SHA-256 digest of a snapshot document without its top-level `revision` field; fields are
/// hashed in order so deduplication never clones or retains the whole JSON value.
fn snapshot_digest(snapshot: &Value) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    if let Some(object) = snapshot.as_object() {
        hasher.update(b"{");
        let mut first = true;
        for (key, value) in object {
            if key == "revision" {
                continue;
            }
            if !first {
                hasher.update(b",");
            }
            first = false;
            hasher.update(serde_json::to_vec(key).unwrap_or_default());
            hasher.update(b":");
            hasher.update(serde_json::to_vec(value).unwrap_or_default());
        }
        hasher.update(b"}");
    } else {
        hasher.update(serde_json::to_vec(snapshot).unwrap_or_default());
    }
    hasher.finalize().into()
}

/// Loads the development override when it is set, otherwise the bundle embedded at compile time.
///
/// The embedded path carries `capabilities.json` into the bundle policy, so `capabilities.host`
/// still grants only `ada.*`; `Bundle::source` alone would leave the policy undeclared.
/// Registers the `nsh-base` components the bundle imports, once per process, before any view exists.
fn ensure_ui_sets() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| set_ui_sets(vec![nsh_base::registry()]));
}

#[cfg(target_os = "linux")]
fn load_bundle(view: &AppView) -> Result<(), String> {
    let bundle = match bundle_path() {
        Some(path) => Bundle::read(&path)
            .map_err(|error| format!("cannot read the NSH bundle {}: {error}", path.display()))?,
        None => embedded_bundle()?,
    };
    view.load(NshApp::Js(bundle));
    Ok(())
}

pub(crate) fn embedded_bundle() -> Result<Bundle, String> {
    let declared =
        nsh_engine::parse_capabilities(include_str!("../../../views/.nsh/out/capabilities.json"))
            .map_err(|error| format!("cannot parse the embedded NSH capabilities: {error}"))?;
    let policy = nsh_engine::Policy {
        declared: Some(declared),
        ..nsh_engine::Policy::default()
    };
    let mut bundle = Bundle::source(embedded_source())
        .with_app_id(Some("dev.ada.views"))
        .with_policy(policy);
    bundle.updater_config = embedded_updater_config();
    Ok(bundle)
}

/// Builds the updater configuration (`nsh-updater.json`) from `views/nsh.json` at compile time,
/// in the exact compact form and key order `nsh package` writes. Returns `None` when the manifest
/// lacks one of the fields, never panicking.
fn embedded_updater_config() -> Option<std::sync::Arc<[u8]>> {
    #[derive(serde::Deserialize)]
    struct Manifest {
        id: String,
        version: String,
        name: String,
        build: u64,
        updater: UpdaterSection,
    }
    #[derive(serde::Deserialize)]
    struct UpdaterSection {
        github: String,
    }
    #[derive(serde::Serialize)]
    struct Config {
        id: String,
        version: String,
        name: String,
        github: String,
        build: u64,
    }

    let manifest: Manifest =
        serde_json::from_str(include_str!("../../../views/nsh.json")).ok()?;
    let config = Config {
        id: manifest.id,
        version: manifest.version,
        name: manifest.name,
        github: manifest.updater.github,
        build: manifest.build,
    };
    let bytes = serde_json::to_vec(&config).ok()?;
    Some(std::sync::Arc::from(bytes))
}

/// Replaces one `asset:` literal in a bundle source with an inline data URI.
fn replace_asset_literal(source: &str, literal: &str, mime: &str, bytes: &[u8]) -> String {
    use base64::Engine as _;
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    source.replace(literal, &format!("data:{mime};base64,{encoded}"))
}

/// The bundle is distributed inside the executable, with no assets directory on disk.
fn embedded_source() -> String {
    let source = replace_asset_literal(
        include_str!("../../../views/.nsh/out/bundle.js"),
        "asset:/assets/identity/icon.png",
        "image/png",
        include_bytes!("../../../views/assets/identity/icon.png"),
    );
    replace_asset_literal(
        &source,
        "asset:/assets/identity/ada-tray.png",
        "image/png",
        include_bytes!("../assets/tray@2x.png"),
    )
}
