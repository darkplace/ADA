//! Shared shell state for the host UI: window/layout geometry, key and tray actions, panels,
//! snapshot payloads, and the typed command bridge. The native screens remain a debug fallback.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value, json};

use crate::debug::{self, Event as Diagnostic, Level, Subsystem};
use crate::{
    data::AppData,
    nsh::{self, Event, NshHost},
    panel::{self, PanelPatch, PanelState},
    snapshot,
    splitter::Geometry,
    theme::{self, Look},
    tray::{self, Action as TrayAction},
};

/// The NSH views' names for the screens the Ctrl+1..4 keys open (`Screen` in `views/types.ts`).
pub(crate) const SCREEN_IDS: [&str; 4] = ["explore", "projects", "tasks", "settings"];
/// Title of the fatal screen when the embedded views fail to start.
pub(crate) const FATAL_LINE: &str = "ADA could not start its interface.";

fn dock_is_open(reported: Option<bool>, active: bool) -> bool {
    reported.unwrap_or(active)
}

fn layout_payload(g: Geometry) -> serde_json::Value {
    json!({
        "leftWidth": g.left_width,
        "leftCollapsed": g.left_collapsed,
        "rightWidth": g.right_width,
        "rightFloating": g.right_floating(),
        "centerWidth": g.center_width(),
        "viewport": g.page_width(),
    })
}

/// The folders a plugin panel may reveal with `openFolder`: every existing project folder plus
/// the app's downloads folder. Empty or missing project folders are skipped.
fn panel_open_roots(data_dir: &std::path::Path, projects: &[(String, PathBuf)]) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = projects
        .iter()
        .map(|(_, folder)| folder.clone())
        .filter(|folder| !folder.as_os_str().is_empty() && folder.is_dir())
        .collect();
    roots.push(data_dir.join("downloads"));
    roots
}

/// The roots a view's `ada.fs.openPath` / `ada.fs.revealPath` may reach: the plugin panel roots
/// plus the app's own data folder (Settings > General > Data opens it). Plugin panels keep
/// [`panel_open_roots`] unchanged.
fn view_open_roots(data_dir: &std::path::Path, projects: &[(String, PathBuf)]) -> Vec<PathBuf> {
    let mut roots = panel_open_roots(data_dir, projects);
    roots.push(data_dir.to_path_buf());
    roots
}

/// QA hook: `ADA_LAYOUT_DEBUG=1` logs the geometry of every `ada.layout` to stderr without changing
/// its JSON; silent for any other value, like the `ADA_THEME`/`ADA_CLOUD` QA overrides.
fn debug_layout(enabled: bool, g: &Geometry, payload: &serde_json::Value) {
    if enabled {
        eprintln!(
            "ADA_LAYOUT_DEBUG window_width={} left_width={} right_width={} left_collapsed={} dock_visible={} dock_open={} viewport={} right_floating={}",
            g.window_width,
            payload["leftWidth"],
            payload["rightWidth"],
            payload["leftCollapsed"],
            g.dock_visible,
            g.dock_open,
            payload["viewport"],
            payload["rightFloating"],
        );
    }
}

fn reopen_target(state: &PanelState, last_active: Option<&str>) -> String {
    state
        .pinned
        .first()
        .cloned()
        .or_else(|| last_active.map(str::to_owned))
        .unwrap_or_else(|| "browser".to_owned())
}

fn pin_patch(state: &PanelState, id: &str) -> PanelPatch {
    let mut patch = PanelPatch::default();
    let mut pinned = state.pinned.clone();
    match pinned.iter().position(|other| other == id) {
        Some(index) => {
            pinned.remove(index);
            if state.active.as_deref() == Some(id) {
                patch.active = Some(None);
            }
        }
        None => pinned.push(id.to_owned()),
    }
    patch.pinned = Some(pinned);
    patch
}

/// The panel the dock was showing, kept when the panel changes: the rail's toggle and the
/// `Ctrl+Shift+B` shortcut reopen it when nothing is pinned.
fn remember_last_active(
    before: Option<&str>,
    next: Option<&str>,
    last: Option<String>,
) -> Option<String> {
    match before {
        Some(id) if next != Some(id) => Some(id.to_owned()),
        _ => last,
    }
}

struct ExamplesBytesJob {
    root: PathBuf,
    asset: ada_domain::ExampleAsset,
    request: Value,
    events: futures_channel::mpsc::UnboundedSender<Event>,
}

struct NeedsBoardJob {
    projects: Vec<(String, PathBuf)>,
    call: nsh_engine::HostCall,
}

/// Bounded pool for `ada.needs.board` reads: a burst of posts never spawns one unbounded thread
/// per call.
fn needs_board_pool() -> &'static std::sync::mpsc::Sender<NeedsBoardJob> {
    static POOL: std::sync::OnceLock<std::sync::mpsc::Sender<NeedsBoardJob>> =
        std::sync::OnceLock::new();
    POOL.get_or_init(|| {
        const WORKERS: usize = 4;
        let (tx, rx) = std::sync::mpsc::channel::<NeedsBoardJob>();
        let rx = Arc::new(std::sync::Mutex::new(rx));
        for index in 0..WORKERS {
            let rx = Arc::clone(&rx);
            let _ = std::thread::Builder::new()
                .name(format!("ada-needs-board-{index}"))
                .spawn(move || loop {
                    let job = {
                        let Ok(guard) = rx.lock() else {
                            break;
                        };
                        match guard.recv() {
                            Ok(job) => job,
                            Err(_) => break,
                        }
                    };
                    job.call
                        .resolve(json!(crate::board::needs_board(job.projects)));
                });
        }
        tx
    })
}

/// Debounce window before a queued reload starts; requests arriving in that window coalesce
/// into the latest one, and requests arriving while a reload runs coalesce into one follow-up.
const RELOAD_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(40);

struct ReloadJob {
    seq: u64,
    database_path: PathBuf,
    data_dir: PathBuf,
    keyring: Result<Arc<dyn ada_store::Keyring>, ada_store::KeyringError>,
    backend: crate::providers::KeyringBackend,
    events: futures_channel::mpsc::UnboundedSender<Event>,
}

/// Starts the single reload worker that performs all database, manifest and keyring reads off
/// the shell thread.
fn spawn_reload_worker() -> Option<std::sync::mpsc::Sender<ReloadJob>> {
    let (tx, rx) = std::sync::mpsc::channel::<ReloadJob>();
    let spawned = std::thread::Builder::new()
        .name("ada-reload-worker".into())
        .spawn(move || {
            while let Ok(first) = rx.recv() {
                let mut job = first;
                std::thread::sleep(RELOAD_DEBOUNCE);
                while let Ok(newer) = rx.try_recv() {
                    job = newer;
                }
                let staged = AppData::stage_reload(
                    &job.database_path,
                    &job.data_dir,
                    job.keyring,
                    job.backend,
                );
                let outcome = crate::data::ReloadOutcome {
                    seq: job.seq,
                    staged,
                };
                if job
                    .events
                    .unbounded_send(Event::Reloaded(Box::new(outcome)))
                    .is_err()
                {
                    break;
                }
            }
        });
    match spawned {
        Ok(_) => Some(tx),
        Err(error) => {
            eprintln!("ADA: reload worker not started: {error}");
            None
        }
    }
}

fn examples_bytes_pool() -> &'static std::sync::mpsc::Sender<ExamplesBytesJob> {
    static POOL: std::sync::OnceLock<std::sync::mpsc::Sender<ExamplesBytesJob>> =
        std::sync::OnceLock::new();
    POOL.get_or_init(|| {
        const WORKERS: usize = 4;
        let (tx, rx) = std::sync::mpsc::channel::<ExamplesBytesJob>();
        let rx = Arc::new(std::sync::Mutex::new(rx));
        for index in 0..WORKERS {
            let rx = Arc::clone(&rx);
            let _ = std::thread::Builder::new()
                .name(format!("ada-examples-bytes-{index}"))
                .spawn(move || {
                    loop {
                        let job = {
                            let Ok(guard) = rx.lock() else {
                                break;
                            };
                            match guard.recv() {
                                Ok(job) => job,
                                Err(_) => break,
                            }
                        };
                        let data = crate::examples_bytes::reply(
                            &job.root,
                            std::slice::from_ref(&job.asset),
                            &job.request,
                        );
                        let _ = job.events.unbounded_send(Event::Chat {
                            name: crate::examples_bytes::COMMAND,
                            data,
                        });
                    }
                });
        }
        tx
    })
}

/// The window is the NSH app: its sidebar, chat, dock rail, terminal and screens are drawn by
/// the views (the target's NSH `AppView` inside the platform window). The shell keeps the
/// data and the store, answers the views' requests, owns the panel state, and nothing else. If the
/// views cannot start it shows the reason in plain text.
pub(crate) struct Shell {
    window: crate::platform::host::Window,
    /// Asynchronous sources drained by the platform host loop.
    pump: Option<crate::platform::host::Pump>,
    data: AppData,
    nsh: Option<NshHost>,
    /// The panel open before the current one, for the toggle (see [`remember_last_active`]).
    last_active: Option<String>,
    /// Why the views are not showing (fatal).
    failure: Option<String>,
    nsh_ready: bool,
    screen: String,
    created: std::time::Instant,
    revision: u64,
    /// The one task whose messages the next snapshot may carry. Empty until the views open one.
    open_task_id: Option<String>,
    /// The project whose lock this app holds for the task on screen (legacy `claims`); `None`
    /// while no task is open here.
    locked_project: Option<String>,
    /// The Appearance settings the shell is drawn with (see [`Shell::apply_appearance`]).
    look: Look,
    /// The views show the dock (reported by them; see [`nsh::LAYOUT`]).
    dock_visible: bool,
    /// Which decorations the window really has (`Client` when `set_decorated(false)`).
    chrome: crate::window::Chrome,
    /// The views' restored panel state; older reports fall back to the stored panel.
    dock_open: Option<bool>,
    /// The Generate panel's job, if one is running.
    generator: crate::media::Generator,
    /// The external Sculta MCP jobs (`sculta.*`).
    sculta: crate::sculta::Host,
    renderer: crate::render::Renderer,
    game: crate::game::Host,
    /// The Settings → Assets probes: the GPU card and the media engines.
    assets: crate::assets::Assets,
    probes: crate::probes::Probes,
    /// The cached models.dev provider/model logo catalog (`ada.glyphs.catalog`).
    brand_glyphs: crate::brand_glyphs::Host,
    library: crate::library::Library,
    /// Loopback HTTP server for streaming local video/audio without `fs.read` grants.
    media_http: Option<crate::media_http::MediaHttp>,
    /// The recipe sidecars: `assets.recipe` and `assets.slice.set`.
    recipe: crate::recipe::Host,
    /// The Builder runs in flight, one per project.
    runs: crate::builder::runs::Runs,
    /// The Plays in flight, one per project.
    plays: crate::builder::play::Plays,
    /// The build-file imports in flight, one per project.
    media_imports: crate::builder::media::Importer,
    /// The AI backend check or configure in flight, if any.
    backends: crate::builder::backend::Backends,
    /// Coalesces `runtime_env`/detection refreshes requested by startup, install/verify success,
    /// recheck and post-install follow-ups (one probe worker at a time, one pending follow-up).
    detection_refresh: crate::detection::RefreshGate,
    /// Coalesces bounded Blender presence probes (one worker at a time, one pending follow-up).
    blender_probe: crate::detection::RefreshGate,
    /// The plugin supervisor (phase P4): one MCP process per enabled plugin, its tools offered in
    /// every turn. `None` when `<dataDir>/plugins` could not be opened. Closed when the app quits.
    plugins: Option<Arc<crate::plugins::runtime::Supervisor>>,
    /// The plugin settings servers (phase P7a): one local HTTP server per plugin, started and
    /// stopped by `plugins.server.*`. Stopped when the app quits.
    servers: Arc<crate::plugins::server::Servers>,
    /// The plugin VNC bridges (phase P7c): a loopback WebSocket per plugin panel, opened by
    /// `plugin.panel.vnc.start` and closed by `plugin.panel.vnc.stop`. Stopped when the app quits.
    vnc: Arc<crate::plugins::vnc::Vnc>,
    /// The `services` probe of `plugins.usage` (phase P7c): `/proc` and the previous CPU sample,
    /// kept across refreshes so a percentage means something.
    services: Arc<crate::plugins::services::Services>,
    /// The integration checks in flight, one per id.
    checker: crate::integrations::Checker,
    /// The TypeSafe/Jev probe, one at a time (see [`crate::jev`]).
    jev: crate::jev::Prober,
    /// The system tray (legacy `ensureTray`), stopped when the app quits.
    tray: tray::Tray,
    /// Cross-process DB/locks watcher (`PRAGMA data_version` + `keys.rev`); stopped on drop.
    _watcher: Option<crate::watch::WatchHandle>,
    /// Sender to the single reload worker; created on the first reload request.
    reload_tx: Option<std::sync::mpsc::Sender<ReloadJob>>,
    /// Sequence of reload requests, so callbacks queued by a write wait for a later reload.
    reload_seq: u64,
    /// Callbacks to run after a reload whose sequence is at least the one that queued them.
    after_reload: Vec<(u64, Box<dyn FnOnce(&mut Shell)>)>,
    /// The single-instance socket (`crate::instance`), which must outlive the shell: dropping it
    /// unbinds. `None` when this machine could not bind it, and then only the bus reaches the app.
    instance: Option<crate::instance::Listener>,
    /// `Settings → General → closeToTray`, read by the close paths.
    close_to_tray: Arc<AtomicBool>,
    /// Set by the tray's Quit before `app.quit()`: a quit is not a close to the tray.
    quitting: Arc<AtomicBool>,
    /// Guards idempotent cleanup between `quit_now` and `app.connect_shutdown`.
    cleaned_up: bool,
    /// Linux AppImage to start detached after cleanup (self-update restart).
    relaunch: Option<PathBuf>,
    /// The `plugins` list last given to the views; `refresh` sends [`crate::plugins::panel::EVENT`]
    /// only when it changes.
    last_plugins: String,
}

/// The task and permission mode named by an `ada.task.save` post, when both parse.
fn task_permission_change(
    action: &str,
    data: &serde_json::Value,
) -> Option<(ada_domain::TaskId, ada_domain::PermissionMode)> {
    if action != crate::commands::TASK_SAVE {
        return None;
    }
    let id = data.get("id")?.as_str()?;
    let mode = data.get("permissionMode")?.as_str()?;
    Some((
        ada_domain::TaskId::new(id).ok()?,
        ada_domain::PermissionMode::parse_effective(mode).ok()?,
    ))
}

/// Notifies the chat host only after a successful save: a rejected `ada.task.save` (for example
/// `auto` without `confirmAuto: true`) changes nothing and notifies nobody.
fn notify_task_permission_change(
    change: Option<(ada_domain::TaskId, ada_domain::PermissionMode)>,
    result: &Result<crate::commands::Outcome, crate::commands::CommandError>,
    notify: impl FnOnce(ada_domain::TaskId, ada_domain::PermissionMode),
) {
    if result.is_ok()
        && let Some((task_id, mode)) = change
    {
        notify(task_id, mode);
    }
}

impl Shell {
    pub fn new(
        data: AppData,
        instance: Option<crate::instance::Channel>,
        window: crate::platform::host::Window,
    ) -> Rc<RefCell<Self>> {
        // The socket and the queue of requests other launches sent: the listener stays in the
        // shell (dropping it unbinds), the queue is drained by the platform host loop below.
        let (instance_messages, instance_listener) = match instance {
            Some(channel) => {
                let (messages, listener) = channel.split();
                (Some(messages), Some(listener))
            }
            None => (None, None),
        };
        let mut data = data;
        eprintln!(
            "ADA window-decorations: {}",
            crate::window::decorations_report(window.is_decorated())
        );
        if let Err(error) = crate::platform::desktop::undecorate_window(&window) {
            eprintln!("ADA: the window stays decorated: {error}");
        }
        let chrome = crate::window::chrome(
            window.is_decorated(),
            crate::platform::desktop::window_has_frame(&window),
        );
        eprintln!("ADA window-chrome: {}", chrome_report(chrome, &window));
        // The interface language the views, the tray and the plugins start in.
        let settings = data.effective_settings();
        let language = settings
            .get("language")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("system");
        let locale = nsh::start_locale(language);
        // The plugin supervisor: its processes live as long as the shell, its tools go into every
        // turn. A store that cannot be opened leaves the turns with only the native tools.
        let plugins = match crate::plugins::supervisor(
            &data.data_dir,
            &data.database_path,
            data.providers.worker_keyring(),
            &locale,
        ) {
            Ok(supervisor) => Some(Arc::new(supervisor)),
            Err(error) => {
                eprintln!("ADA: plugin tools unavailable ({error})");
                None
            }
        };
        // The settings servers live as long as the shell, not as long as one plugin post: a
        // started server keeps serving until it is stopped or the plugin is disabled, removed or
        // reconfigured.
        let servers = Arc::new(
            crate::plugins::server::Servers::new(&data.data_dir).with_language(locale.clone()),
        );
        // The VNC bridges and the `services` probe share the shell's lifetime for the same reason:
        // a bridge serves until it is stopped, and the CPU percentage is a delta between looks.
        let vnc = Arc::new(crate::plugins::vnc::Vnc::new());
        let services = Arc::new(crate::plugins::services::Services::new());
        // The Rust side keeps the store and the data; NSH gets a JSON copy. The installed plugins
        // are read once here so the first snapshot already carries the rail.
        data.refresh_plugins(plugins.as_deref());
        let last_plugins = serde_json::to_string(&data.plugins).unwrap_or_default();
        // A stored `panel.state` may name a plugin that was disabled or removed since it was
        // written: the registry is the truth, so the ghost id is dropped (and stored that way).
        let repaired = panel::repaired(&data.panel, &panel::registry(&data.plugins));
        if repaired != data.panel {
            if let Some(store) = &data.store {
                match repaired.save(store, panel::now_ms()) {
                    Ok(()) => data.panel_stored = true,
                    Err(error) => eprintln!("ADA: panel state not stored: {error}"),
                }
            }
            data.panel = repaired;
        }
        let look = Look::from_startup_settings(&settings);
        let media_http = match crate::media_http::MediaHttp::start(
            data.data_dir.join("examples"),
            &data.projects,
        ) {
            Ok(server) => Some(server),
            Err(error) => {
                eprintln!("ADA: media_http unavailable ({error})");
                None
            }
        };
        let initial_snapshot = snapshot::with_media_base_url(
            snapshot::build_open(&data, 1, None),
            media_http
                .as_ref()
                .map(crate::media_http::MediaHttp::base_url)
                .as_deref(),
        );
        let (host, events) = NshHost::start(
            initial_snapshot,
            crate::chat::ChatHost::new(data.database_path.clone(), data.providers.worker_keyring())
                .with_plugins(plugins.clone())
                .with_credential_store(data.providers.credential_store()),
            SCREEN_IDS[1],
        );
        let (nsh, events, failure) = match host {
            Ok(host) => (Some(host), Some(events), None),
            Err(error) => {
                eprintln!("nsh-error: {error}");
                (None, None, Some(error))
            }
        };

        // On macOS/Windows the views own the native window: `Window::hide/show/focus` emit
        // `ada.window.action` through this channel (a no-op while no views are mounted).
        #[cfg(not(target_os = "linux"))]
        window.set_event_sink(nsh.as_ref().map(NshHost::host_channel));

        window.mount(nsh.as_ref(), failure.as_deref());

        // The tray: its texts follow the interface language the views start in, and its entries
        // arrive on this channel, drained by the platform host loop below.
        let close_to_tray = Arc::new(AtomicBool::new(tray::close_to_tray_setting(&settings)));
        let quitting = Arc::new(AtomicBool::new(false));
        let (tray_actions, tray_events) = futures_channel::mpsc::unbounded::<TrayAction>();
        let tray = tray::start(&locale, tray_actions);
        let mut shell = Self {
            window,
            pump: Some(crate::platform::host::Pump {
                tray: tray_events,
                instance: instance_messages,
                events,
            }),
            data,
            nsh,
            last_active: None,
            failure,
            nsh_ready: false,
            screen: SCREEN_IDS[1].into(),
            created: std::time::Instant::now(),
            revision: 1,
            open_task_id: None,
            locked_project: None,
            look,
            dock_visible: false,
            dock_open: None,
            chrome,
            generator: crate::media::Generator::with_lifecycle(),
            sculta: crate::sculta::Host::new(),
            renderer: crate::render::Renderer::default(),
            game: crate::game::Host::default(),
            assets: crate::assets::Assets::new(),
            probes: crate::probes::Probes::default(),
            brand_glyphs: crate::brand_glyphs::Host::default(),
            library: crate::library::Library::default(),
            media_http,
            recipe: crate::recipe::Host::new(),
            runs: crate::builder::runs::Runs::new(),
            plays: crate::builder::play::Plays::new(),
            media_imports: crate::builder::media::Importer::new(),
            backends: crate::builder::backend::Backends::new(),
            detection_refresh: crate::detection::RefreshGate::default(),
            blender_probe: crate::detection::RefreshGate::default(),
            plugins,
            servers,
            vnc,
            services,
            checker: crate::integrations::Checker::new(),
            jev: crate::jev::Prober::new(),
            tray,
            _watcher: None,
            reload_tx: None,
            reload_seq: 0,
            after_reload: Vec::new(),
            instance: instance_listener,
            close_to_tray,
            quitting,
            cleaned_up: false,
            relaunch: None,
            last_plugins,
        };
        if let Some(host) = &shell.nsh {
            let trace_events = host.events.clone();
            crate::plugins::trace::set_emitter(Some(std::sync::Arc::new(move |name, data| {
                let _ = trace_events.unbounded_send(Event::Chat { name, data });
            })));
            let watch_events = host.events.clone();
            shell._watcher = crate::watch::WatchHandle::spawn(
                shell.data.database_path.clone(),
                shell.data.data_dir.clone(),
                crate::watch::DEFAULT_INTERVAL,
                move |_| {
                    let _ = watch_events.unbounded_send(Event::Refresh);
                },
            )
            .ok();
        }
        if shell.failure.is_some() {
            debug::event(Subsystem::Views, Level::Error, Diagnostic::StartupFailed);
        }
        // The startup probes run off the UI thread.
        shell.refresh_models_on_startup();
        shell.probe_detection_on_startup();
        if let Some(host) = &shell.nsh {
            let events = host.events.clone();
            let _ = std::thread::Builder::new()
                .name("ada-docker-probe".into())
                .spawn(move || {
                    let status = crate::workspace::probe_docker();
                    let _ = events.unbounded_send(Event::Docker(status));
                });
        }
        crate::assets::diagnostic_probes(&settings);
        if let Some(host) = &shell.nsh {
            let events = host.events.clone();
            crate::engine_lifecycle::shared().subscribe(Arc::new(move || {
                let _ = events.unbounded_send(Event::EngineLifecycle);
            }));
        }
        crate::engine_lifecycle::shared().refresh(&settings);
        shell.backend_command(crate::builder::backend::STATUS, &serde_json::Value::Null);
        // Retention runs once per launch behind `autoDeleteEnabled`, also off the UI thread.
        shell.prune_retention_on_startup();

        // The legacy `notify` skipped a notification while the app window had the focus.
        crate::notify::set_window_focused(shell.window.is_active());
        let shell = Rc::new(RefCell::new(shell));
        crate::platform::host::attach(&shell);
        shell
    }

    /// The platform window handle, used by the Linux host wiring.
    pub(crate) fn platform_window(&self) -> &crate::platform::host::Window {
        &self.window
    }

    /// Takes the platform pump sources so the host loop can own and drain them.
    pub(crate) fn take_pump(&mut self) -> Option<crate::platform::host::Pump> {
        self.pump.take()
    }

    /// The host channel of the NSH view, when the views started.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub(crate) fn host_channel(&self) -> Option<nsh_engine::HostChannel> {
        self.nsh.as_ref().map(NshHost::host_channel)
    }

    /// Whether the shell has released its resources and should stop its pump.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub(crate) fn is_closed(&self) -> bool {
        self.cleaned_up
    }

    /// Shows the fatal screen when the views load but never report state.
    pub(crate) fn check_ready_timeout(&mut self) {
        if self.nsh.is_some()
            && !self.nsh_ready
            && self.failure.is_none()
            && self.created.elapsed() >= nsh::READY_TIMEOUT
        {
            self.fail(format!(
                "the views reported no state within {} s",
                nsh::READY_TIMEOUT.as_secs()
            ));
        }
    }

    /// Ctrl+F: open Explore and focus the search box.
    pub(crate) fn focus_search(&mut self) {
        self.navigate(SCREEN_IDS[0]);
        if let Some(host) = &self.nsh {
            host.send(nsh::FOCUS, json!({ "target": "search" }));
        }
    }

    pub(crate) fn on_nsh_event(&mut self, event: Event) {
        match event {
            Event::State(report) => {
                self.screen = report.screen.clone();
                if !self.nsh_ready {
                    debug::event(Subsystem::Views, Level::Info, Diagnostic::Mounted);
                    eprintln!(
                        "ADA: NSH views mounted and reported state {} ms after the shell was created",
                        self.created.elapsed().as_millis()
                    );
                }
                if !self.nsh_ready {
                    self.send_layout();
                    // The views build their title bar when they mount; telling them here, after
                    // their listeners exist, is what keeps a compositor-decorated window from
                    // stacking a second bar (`ada.window.chrome`).
                    self.send_chrome();
                }
                self.nsh_ready = true;
                let open = report
                    .open_task_id
                    .clone()
                    .filter(|id| self.data.tasks.iter().any(|task| task.id.as_str() == id));
                if let Some(id) = &open {
                    self.open_task_id = Some(id.clone());
                }
                // The lock follows the task on screen: the first open task of a project takes it
                // and leaving the task screen releases it (legacy `claims`).
                let held = if self.screen == "task" {
                    open.as_deref().and_then(|id| self.project_of(id))
                } else {
                    None
                };
                self.hold_project(held);
            }
            Event::Refresh => self.refresh(),
            Event::Reloaded(outcome) => self.apply_reload_outcome(*outcome),
            Event::ProviderModels => {
                self.data.model_catalog =
                    crate::models::ModelCatalog::load(&self.data.data_dir);
                self.data.providers.refresh_presence_for(&self.data.settings);
                self.data.providers.selected = crate::pair::effective_selection_pair(
                    &self.data.providers.selected,
                    &self.data.model_catalog,
                );
                self.send_snapshot();
                self.refresh_cli_sessions();
            }
            Event::CliSessions(sessions) => {
                self.data.providers.apply_cli_sessions(sessions);
                self.send_snapshot();
            }
            Event::Dock(shown, open) => {
                if self.dock_visible != shown || self.dock_open != open {
                    self.dock_visible = shown;
                    self.dock_open = open;
                }
                self.send_layout();
            }
            Event::Window(crate::window::Command::Close) => self.close(),
            Event::Window(command) => {
                if let Err(error) = command.run(&self.window) {
                    eprintln!("ADA: {error}");
                }
            }
            Event::OpenTask(data) => self.open_task(data),
            Event::CloseTask(data) => self.close_task(data),
            Event::TaskHistory(data) => self.task_history(data),
            Event::TaskPlanGenerate(data) => {
                let Some(host) = &self.nsh else { return };
                let events = host.events.clone();
                crate::task_plan::handle(
                    self.data.database_path.clone(),
                    data,
                    self.data.effective_settings(),
                    self.data.providers.worker_keyring(),
                    std::sync::Arc::new(move |name, data| {
                        let _ = events.unbounded_send(Event::Chat { name, data });
                    }),
                );
            }
            Event::NeedsBoard(call) => {
                let projects: Vec<_> = self
                    .data
                    .projects
                    .iter()
                    .filter(|project| !project.folder.trim().is_empty())
                    .map(|project| (project.id.as_str().to_owned(), project.folder.clone().into()))
                    .collect();
                if let Err(error) = needs_board_pool().send(NeedsBoardJob { projects, call }) {
                    let job = error.0;
                    job.call
                        .resolve(json!(crate::board::needs_board(job.projects)));
                }
            }
            Event::ViewTool(data) => {
                let reply = crate::view_tools::answer(&self.data, data);
                if let Some(host) = &self.nsh {
                    host.send(crate::view_tools::RESULT, reply);
                }
            }
            Event::QualityMetrics(data) => {
                let reply = match self.data.store.as_ref() {
                    Some(store) => crate::quality::metrics_event(store, &data),
                    None => Err("the database is unavailable".into()),
                };
                if let Some(host) = &self.nsh {
                    match reply {
                        Ok(value) => {
                            host.send(crate::quality::EVENT, value);
                        }
                        Err(error) => {
                            eprintln!("ADA: quality.metrics rejected: {error}");
                            host.send(
                                crate::quality::EVENT,
                                json!({
                                    "schema": crate::quality::SCHEMA_VERSION,
                                    "error": { "code": "rejected", "message": error },
                                }),
                            );
                        }
                    }
                }
            }
            Event::PipelineSelfCheck(data) => {
                let Some(host) = &self.nsh else { return };
                let events = host.events.clone();
                let database_path = self.data.database_path.clone();
                let spawned = std::thread::Builder::new()
                    .name("ada-pipeline-selfcheck".into())
                    .spawn(move || {
                        let reply = match ada_store::Store::open(&database_path) {
                            Ok(store) => match crate::pipeline::self_check_event(&store, &data) {
                                Ok(report) => report,
                                Err(error) => {
                                    eprintln!("ADA: pipeline.selfcheck rejected: {error}");
                                    json!({
                                        "error": { "code": "rejected", "message": error },
                                    })
                                }
                            },
                            Err(error) => {
                                let message = format!("the database is unavailable: {error}");
                                eprintln!("ADA: pipeline.selfcheck rejected: {message}");
                                json!({
                                    "error": { "code": "unavailable", "message": message },
                                })
                            }
                        };
                        let _ = events.unbounded_send(Event::PipelineSelfCheckReply(reply));
                    });
                if let Err(error) = spawned {
                    let message = format!("pipeline.selfcheck worker not started: {error}");
                    eprintln!("ADA: {message}");
                    if let Some(host) = &self.nsh {
                        host.send(
                            crate::pipeline::SELF_CHECK_EVENT,
                            json!({ "error": { "code": "unavailable", "message": message } }),
                        );
                    }
                }
            }
            Event::PipelineSelfCheckReply(reply) => {
                if let Some(host) = &self.nsh {
                    host.send(crate::pipeline::SELF_CHECK_EVENT, reply);
                }
                self.refresh();
            }
            Event::FsOpen { action, data } => {
                let projects: Vec<(String, std::path::PathBuf)> = self
                    .data
                    .projects
                    .iter()
                    .filter(|p| !p.folder.trim().is_empty())
                    .map(|p| (p.id.as_str().to_owned(), std::path::PathBuf::from(&p.folder)))
                    .collect();
                let roots = view_open_roots(&self.data.data_dir, &projects);
                let reply = crate::fs_open::handle_in_projects(action, &data, &projects, &roots);
                if reply["ok"] == false {
                    eprintln!("ADA: {action} rejected: {}", reply["error"]);
                }
                if let Some(host) = &self.nsh {
                    host.send(crate::fs_open::REPLY, reply);
                }
            }
            Event::ShellUrl(data) => {
                let reply = crate::open_url::handle(&data);
                if reply["ok"] == false {
                    eprintln!(
                        "ADA: {} rejected: {}",
                        crate::open_url::OPEN_URL,
                        reply["error"]
                    );
                }
                if let Some(host) = &self.nsh {
                    host.send(crate::open_url::REPLY, reply);
                }
            }
            Event::AppImageRestart(path) => {
                self.relaunch = Some(path);
                self.quit_now();
            }
            Event::FsPick { action, data } => {
                let Some(host) = &self.nsh else { return };
                let events = host.events.clone();
                let emit: crate::fs_pick::Emit = std::sync::Arc::new(move |name, data| {
                    let _ = events.unbounded_send(Event::Chat { name, data });
                });
                crate::fs_pick::handle(action, data, emit);
            }
            Event::MediaOp { action, data } => {
                let Some(host) = &self.nsh else { return };
                let folder = data
                    .get("projectId")
                    .and_then(|id| id.as_str())
                    .and_then(|id| self.data.projects.iter().find(|p| p.id.as_str() == id))
                    .filter(|p| !p.folder.trim().is_empty())
                    .map(|p| PathBuf::from(p.folder.clone()));
                let events = host.events.clone();
                crate::library::ops::handle(
                    action,
                    data,
                    folder,
                    std::sync::Arc::new(move |name, data| {
                        let _ = events.unbounded_send(Event::Chat { name, data });
                    }),
                );
            }
            Event::Intent { action, data } => {
                let Some(host) = &self.nsh else { return };
                let events = host.events.clone();
                let project = if action == crate::intent::SPEC {
                    let id = data
                        .get("projectId")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    crate::intent::resolve_project(
                        self.data.store.as_ref(),
                        &self.data.projects,
                        id,
                    )
                    .map(Some)
                } else {
                    Ok(None)
                };
                crate::intent::handle_resolved(
                    action,
                    data,
                    self.data.effective_settings(),
                    project,
                    self.data.providers.worker_keyring(),
                    self.data.model_catalog.clone(),
                    std::sync::Arc::new(move |name, data| {
                        let _ = events.unbounded_send(Event::Chat { name, data });
                    }),
                );
            }
            Event::Wave4 { action, data } => {
                let Some(host) = &self.nsh else { return };
                let events = host.events.clone();
                crate::wave4::handle(
                    action,
                    data,
                    crate::wave4::Ctx {
                        settings: self.data.effective_settings(),
                        keyring: self.data.providers.worker_keyring(),
                        database: self.data.database_path.clone(),
                        data_dir: self.data.data_dir.clone(),
                        projects: self.data.projects.clone(),
                        model_catalog: self.data.model_catalog.clone(),
                        credential_store: self.data.providers.credential_store(),
                    },
                    std::sync::Arc::new(move |name, data| {
                        let _ = events.unbounded_send(Event::Chat { name, data });
                    }),
                );
            }
            Event::TaskAttachmentSave(data) => {
                let Some(host) = &self.nsh else { return };
                let events = host.events.clone();
                let emit: crate::fs_pick::Emit = std::sync::Arc::new(move |name, data| {
                    let _ = events.unbounded_send(Event::Chat { name, data });
                });
                crate::fs_pick::handle_task_attachment_save(
                    self.data.database_path.clone(),
                    data,
                    emit,
                );
            }
            Event::PdfExport(data) => {
                let Some(host) = &self.nsh else { return };
                let events = host.events.clone();
                let emit: crate::pdf::Emit = std::sync::Arc::new(move |name, data| {
                    let _ = events.unbounded_send(Event::Chat { name, data });
                });
                crate::pdf::handle(data, emit);
            }
            Event::MediaExportUiKit(data) => {
                let Some(host) = &self.nsh else { return };
                let folder = data
                    .get("projectId")
                    .and_then(|id| id.as_str())
                    .and_then(|id| self.data.projects.iter().find(|p| p.id.as_str() == id))
                    .filter(|p| !p.folder.trim().is_empty())
                    .map(|p| PathBuf::from(p.folder.clone()));
                let events = host.events.clone();
                let emit: crate::media::kit::Emit = std::sync::Arc::new(move |name, data| {
                    let _ = events.unbounded_send(Event::Chat { name, data });
                });
                crate::media::kit::handle(data, folder, emit);
            }
            Event::PromptRefine(data) => {
                let Some(host) = &self.nsh else { return };
                let events = host.events.clone();
                let settings = self.data.effective_settings();
                crate::prompt::handle(&settings, data, std::sync::Arc::new(move |name, data| {
                    let _ = events.unbounded_send(Event::Chat { name, data });
                }));
            }
            Event::RecapGenerate(data) => {
                let Some(host) = &self.nsh else { return };
                let events = host.events.clone();
                crate::recap::handle(self.data.database_path.clone(), data, std::sync::Arc::new(move |name, data| {
                    let _ = events.unbounded_send(Event::Chat { name, data });
                    let _ = events.unbounded_send(Event::Refresh);
                }));
            }
            Event::ExamplesBytes(data) => {
                let Some(host) = &self.nsh else { return };
                let events = host.events.clone();
                let root = self.data.data_dir.join("examples");
                let asset = data["id"]
                    .as_str()
                    .and_then(|id| self.data.catalog.assets.iter().find(|a| a.id.as_str() == id))
                    .cloned();
                let Some(asset) = asset else {
                    let reply = crate::examples_bytes::reply(&root, &[], &data);
                    let _ = events.unbounded_send(Event::Chat {
                        name: crate::examples_bytes::COMMAND,
                        data: reply,
                    });
                    return;
                };
                if let Err(err) = examples_bytes_pool().send(ExamplesBytesJob {
                    root,
                    asset,
                    request: data,
                    events,
                }) {
                    let job = err.0;
                    let _ = job.events.unbounded_send(Event::Chat {
                        name: crate::examples_bytes::COMMAND,
                        data: json!({
                            "requestId": job.request["requestId"],
                            "id": job.request["id"],
                            "which": job.request["which"],
                            "error": "examples worker pool unavailable",
                        }),
                    });
                }
            }
            Event::Chat { name, data } => {
                let spec_event = name == crate::intent::SPEC;
                let plan_generated = name == crate::task_plan::COMMAND
                    && data.get("ok").and_then(Value::as_bool) == Some(true);
                let plan_task_id = data
                    .get("taskId")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                if name == crate::health::PROVIDER_MODELS {
                    self.data.model_catalog =
                        crate::models::ModelCatalog::load(&self.data.data_dir);
                    if let Some(provider) = data
                        .get("providerId")
                        .or_else(|| data.get("provider"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|provider| !provider.is_empty())
                    {
                        let source = data
                            .get("credentialSource")
                            .and_then(Value::as_str)
                            .and_then(crate::providers::CredentialSource::parse)
                            .unwrap_or(crate::providers::CredentialSource::None);
                        let state = data
                            .get("credentialState")
                            .and_then(Value::as_str)
                            .and_then(crate::providers::CredentialState::parse)
                            .unwrap_or(crate::providers::CredentialState::Missing);
                        self.data
                            .providers
                            .apply_probe_state(&self.data.settings, provider, source, state);
                    }
                    self.data.providers.refresh_presence_for(&self.data.settings);
                    self.data.providers.selected = crate::pair::effective_selection_pair(
                        &self.data.providers.selected,
                        &self.data.model_catalog,
                    );
                    self.send_snapshot();
                    self.refresh_cli_sessions();
                }
                if name == crate::health::RUNTIME_HEALTH {
                    let mut updated = false;
                    if let Some(runtimes) = data.get("runtimes").and_then(|v| v.as_array()) {
                        for row in runtimes {
                            if let Some(rt) = row.get("runtime").and_then(|v| v.as_str()) {
                                self.data.runtime_health.insert(rt.to_owned(), row.clone());
                                updated = true;
                            }
                        }
                    } else if let Some(runtimes) = data.get("runtimes").and_then(|v| v.as_object()) {
                        for (k, v) in runtimes {
                            self.data.runtime_health.insert(k.clone(), v.clone());
                            updated = true;
                        }
                    }
                    if updated {
                        self.send_snapshot();
                    }
                }
                if matches!(name, crate::chat::STARTED | crate::chat::DONE | crate::chat::ERROR) {
                    if let Some(id) = data["taskId"].as_str().and_then(|id| ada_domain::TaskId::new(id).ok()) {
                        if name == crate::chat::STARTED {
                            self.pipeline_task_started(&id);
                        } else {
                            self.pipeline_task_finished(&id, data["error"].as_str());
                        }
                    }
                }
                if matches!(
                    name,
                    crate::tooling::TOOLING_INSTALL | crate::tooling::TOOLING_VERIFY
                ) && data.get("id").and_then(Value::as_str) == Some("rea")
                {
                    self.refresh_rea_integration();
                }
                if crate::tooling::completion_refreshes_capabilities(name, &data) {
                    let dirs = crate::tooling::resolved_search_dirs(&data);
                    if !dirs.is_empty() {
                        crate::platform::which::add_search_dirs(&dirs);
                    }
                    self.request_detection_refresh();
                    self.refresh_capability_views(name, &data);
                    if matches!(
                        name,
                        crate::tooling::TOOLING_INSTALL | crate::tooling::TOOLING_VERIFY
                    ) && data.get("id").and_then(Value::as_str) == Some("zword")
                    {
                        self.check_integration(&json!({"id": "zword"}));
                    }
                }
                let game_assets_changed = if name == crate::sculta::STATUS {
                    let previous = crate::runtime_env::current_game_assets();
                    let next = crate::runtime_env::set_game_assets_sculta(
                        crate::sculta::game_asset_detection(&data),
                    );
                    self.probe_blender_detection();
                    next != previous
                } else {
                    false
                };
                let credential_changed =
                    matches!(name, crate::chat::ERROR | crate::health::SPECIALIST_AUTH);
                if let Some(host) = &self.nsh {
                    host.send(name, data);
                }
                if game_assets_changed {
                    self.send_snapshot();
                }
                if credential_changed {
                    if name == crate::health::SPECIALIST_AUTH {
                        self.data.providers.refresh_presence_for(&self.data.settings);
                    }
                    self.send_snapshot();
                }
                if spec_event {
                    // Automatic and manual Spec events refresh `project.spec` (present/paths,
                    // generating, error) without blocking the reply.
                    self.refresh();
                }
                if plan_generated
                    && let Some(task_id) = plan_task_id
                    && self.open_task_id.as_deref() == Some(task_id.as_str())
                {
                    self.send_snapshot();
                }
            }
            Event::PipelineGate(finished) => {
                let result = (|| {
                    let (store, env) = self.pipeline_store()?;
                    crate::pipeline::finish_gate(store, &env, finished)
                })();
                match result {
                    Ok(outcome) => {
                        self.refresh();
                        self.start_pipeline_task(&outcome.id);
                    }
                    Err(error) => eprintln!("ADA: pipeline gate: {error}"),
                }
            }
            Event::Terminal { name, data } => {
                crate::terminal::trace(&format!("queue->GTK begin {name}"));
                if let Some(host) = &self.nsh {
                    if name == crate::terminal::START {
                        let events = host.events.clone();
                        host.terminal.post(
                            name,
                            data,
                            std::sync::Arc::new(move |name, data| {
                                let _ = events.unbounded_send(Event::Terminal { name, data });
                            }),
                        );
                        crate::terminal::trace("GTK terminal start returned");
                        return;
                    }
                    if name != crate::terminal::RECT
                        && name != crate::terminal::CLEAR
                        && name != crate::terminal::RESIZE
                    {
                        host.send(name, data);
                    }
                }
                crate::terminal::trace(&format!("queue->GTK end {name}"));
            }
            Event::Render { action, data } => {
                let Some(host) = &self.nsh else { return };
                let events = host.events.clone();
                let emit: crate::media::Emit = std::sync::Arc::new(move |name, data| {
                    let _ = events.unbounded_send(Event::Chat { name, data });
                });
                self.renderer.handle(&self.data.projects, action, data, &emit);
            }
            Event::Game { action, data } => {
                let Some(host) = &self.nsh else { return };
                if self.game.handle(&self.data.projects, action, data, host.events.clone()) {
                    self.send_snapshot();
                }
            }
            Event::GameFinished { project_id, result } => {
                self.game.finish(project_id, result);
                self.send_snapshot();
            }
            Event::EngineLifecycle => {
                self.send_snapshot();
            }
            Event::Generate { action, data } => {
                let Some(host) = &self.nsh else { return };
                let events = host.events.clone();
                let emit: crate::media::Emit = std::sync::Arc::new(move |name, data| {
                    let _ = events.unbounded_send(Event::Chat { name, data });
                });
                self.generator.handle(
                    &self.data.projects,
                    &self.data.effective_settings(),
                    action,
                    data,
                    &emit,
                );
            }
            Event::Sculta { action, data } => {
                let Some(host) = &self.nsh else { return };
                let events = host.events.clone();
                let emit: crate::sculta::Emit = std::sync::Arc::new(move |name, data| {
                    let _ = events.unbounded_send(Event::Chat { name, data });
                });
                self.sculta.handle(
                    &self.data.projects,
                    &self.data.effective_settings(),
                    &self.data.data_dir,
                    action,
                    data,
                    &emit,
                );
            }
            Event::Assets { action, data } => {
                let Some(host) = &self.nsh else { return };
                let events = host.events.clone();
                let emit: crate::assets::Emit = std::sync::Arc::new(move |name, data| {
                    let _ = events.unbounded_send(Event::AssetsReply { name, data });
                });
                if !self
                    .assets
                    .handle(&self.data.effective_settings(), action, &data, &emit)
                {
                    eprintln!("ADA: {action} not started (already running or rejected)");
                }
            }
            Event::AssetsReply { name, data } => {
                if let Some(host) = &self.nsh {
                    host.send(name, data);
                }
            }
            Event::Library(data) => {
                let Some(host) = &self.nsh else { return };
                host.set_asset_dirs(&self.data.data_dir, &self.data.projects);
                let project_id = data.get("projectId").cloned().unwrap_or(serde_json::Value::Null);
                let folder = project_id
                    .as_str()
                    .and_then(|id| self.data.projects.iter().find(|p| p.id.as_str() == id))
                    .filter(|p| !p.folder.trim().is_empty())
                    .map(|p| p.folder.clone().into());
                let events = host.events.clone();
                self.library.start(project_id, folder, move |data| {
                    let _ = events.unbounded_send(Event::Chat {
                        name: crate::library::COMMAND,
                        data,
                    });
                });
            }
            Event::MediaUrl(data) => {
                let Some(host) = &self.nsh else { return };
                let project_id = data.get("projectId").cloned().unwrap_or(serde_json::Value::Null);
                let asset_id = data
                    .get("assetId")
                    .and_then(|id| id.as_str())
                    .unwrap_or_default()
                    .to_owned();
                let folder = project_id
                    .as_str()
                    .and_then(|id| self.data.projects.iter().find(|p| p.id.as_str() == id))
                    .filter(|p| !p.folder.trim().is_empty())
                    .map(|p| p.folder.clone().into());
                let events = host.events.clone();
                let media_base_url = self
                    .media_http
                    .as_ref()
                    .map(crate::media_http::MediaHttp::base_url);
                host.set_asset_dirs(&self.data.data_dir, &self.data.projects);
                if let Some(srv) = &self.media_http {
                    srv.update_projects(&self.data.projects);
                }
                self.library.resolve_with_base(
                    project_id,
                    asset_id,
                    folder,
                    media_base_url,
                    move |data| {
                        let _ = events.unbounded_send(Event::Chat {
                            name: crate::library::URL,
                            data,
                        });
                    },
                );
            }
            Event::MediaBytes(data) => {
                let Some(host) = &self.nsh else { return };
                let project_id = data.get("projectId").cloned().unwrap_or(serde_json::Value::Null);
                let asset_id = data
                    .get("assetId")
                    .and_then(|id| id.as_str())
                    .unwrap_or_default()
                    .to_owned();
                let folder = project_id
                    .as_str()
                    .and_then(|id| self.data.projects.iter().find(|p| p.id.as_str() == id))
                    .filter(|p| !p.folder.trim().is_empty())
                    .map(|p| p.folder.clone().into());
                let events = host.events.clone();
                if !self.library.bytes(project_id, asset_id, folder, move |data| {
                    let _ = events.unbounded_send(Event::Chat {
                        name: crate::library::BYTES,
                        data,
                    });
                }) {
                    eprintln!(
                        "ADA: {} not started (already running)",
                        crate::library::BYTES
                    );
                }
            }
            Event::Recipe { action, data } => {
                let Some(host) = &self.nsh else { return };
                let project_id = data.get("projectId").cloned().unwrap_or(serde_json::Value::Null);
                let folder = project_id
                    .as_str()
                    .and_then(|id| self.data.projects.iter().find(|p| p.id.as_str() == id))
                    .filter(|p| !p.folder.trim().is_empty())
                    .map(|p| p.folder.clone().into());
                let events = host.events.clone();
                if !self.recipe.start(action, data, folder, move |name, data| {
                    let _ = events.unbounded_send(Event::Chat { name, data });
                }) {
                    eprintln!("ADA: {action} not started (already running)");
                }
            }
            Event::Probe(name) => {
                if let Some(host) = &self.nsh {
                    let events = host.events.clone();
                    if name == crate::quota::PROBE {
                        let started = self.probes.start_quotas(
                            self.data.effective_settings(),
                            self.data.providers.worker_keyring(),
                            self.data.providers.credential_store(),
                            move |data| {
                                let _ = events
                                    .unbounded_send(Event::ProbeReply { name, data });
                            },
                        );
                        if !started {
                            eprintln!("ADA: {name} not started (already running)");
                        }
                    } else {
                        let ledger = (name == crate::probes::USAGE)
                            .then(|| {
                                crate::usage::probe(
                                    self.data.store.as_ref(),
                                    &self.data.effective_settings(),
                                    crate::usage::now_ms(),
                                )
                            })
                            .flatten();
                        self.probes.start(
                            name,
                            self.data.providers.selected.provider.clone(),
                            self.data.effective_settings(),
                            self.data.providers.worker_keyring(),
                            self.data.providers.credential_store(),
                            ledger,
                            move |data| {
                                let _ = events.unbounded_send(Event::ProbeReply { name, data });
                            },
                        );
                    }
                }
            }
            Event::ProbeReply { name, data } => {
                if name == crate::quota::PROBE {
                    if let Some(rows) = data.as_array() {
                        self.data.quotas = rows.clone();
                    }
                }
                if let Some(host) = &self.nsh {
                    host.send(name, data);
                }
            }
            Event::Docker(status) => {
                self.data.docker = Some(status);
                self.send_snapshot();
            }
            Event::Detection(detection) => {
                eprintln!(
                    "ADA: detection: engines ready={} toolchains found={} agents detected={} rea={}",
                    detection.engines.iter().filter(|e| e.ready).count(),
                    detection.toolchains.iter().filter(|t| t.found).count(),
                    detection.agents.iter().filter(|a| a.detected).count(),
                    detection.rea.state.as_str()
                );
                let rea_check = crate::integrations::check_rea_status(&detection.rea);
                if let Some(host) = &self.nsh {
                    host.send(crate::detection::EVENT, detection.to_json());
                    host.send(
                        crate::integrations::STATUS,
                        crate::integrations::event_json(crate::integrations::Id::Rea, &rea_check),
                    );
                }
                self.data.integrations.insert(
                    crate::integrations::Id::Rea.as_str().to_owned(),
                    rea_check,
                );
                if !self.backends.is_running() {
                    let status = crate::builder::backend::status_from(
                        &detection.agents,
                        &self.data.effective_settings(),
                    );
                    if let Some(host) = &self.nsh {
                        host.send(crate::builder::backend::EVENT, status.to_json());
                    }
                    self.data.backend = Some(status);
                }
                self.data.detection = Some(detection);
                self.send_snapshot();
            }
            Event::DetectionRefresh { action, data } => {
                let Some(host) = &self.nsh else { return };
                host.send(
                    action,
                    crate::wave4::with_request_id(
                        &data,
                        serde_json::json!({"ok": true, "started": true}),
                    ),
                );
                self.request_detection_refresh();
            }
            Event::GameAssetsRefresh => self.refresh_game_assets(),
            Event::GameAssetsBlender(blender) => {
                let previous = crate::runtime_env::current_game_assets();
                let next = crate::runtime_env::set_game_assets_blender(blender);
                if next != previous {
                    self.send_snapshot();
                }
            }
            Event::BackendCommand { action, data } => self.backend_command(action, &data),
            Event::Backend(status) => {
                debug::probe(Subsystem::Engines, debug::State::from_probe(status.state.as_str()), None);
                eprintln!(
                    "ADA: builder backend: {} {}",
                    status.state.as_str(),
                    status.name.as_deref().unwrap_or("-")
                );
                let saved = status.saved;
                if let Some(host) = &self.nsh {
                    host.send(crate::builder::backend::EVENT, status.to_json());
                }
                self.data.backend = Some(status);
                if saved {
                    self.refresh();
                } else {
                    self.send_snapshot();
                }
            }
            Event::RunCommand { action, data } => {
                let project_id = data["projectId"].as_str().unwrap_or("").to_owned();
                let builder_command = action == crate::builder::runs::START
                    || action == crate::builder::runs::CANCEL;
                // A new start or cancel supersedes the previous refusal for the project.
                if builder_command && !project_id.is_empty() {
                    self.data.live_rejects.remove(&project_id);
                }
                if let Some(rejected) = self.run_command(action, &data) {
                    eprintln!("ADA: host command rejected (details sent to the view)");
                    if action == crate::builder::runs::START && !project_id.is_empty() {
                        self.data.live_rejects.insert(project_id.clone(), rejected.clone());
                    }
                    if let Some(host) = &self.nsh {
                        let update = crate::builder::runs::Update::Rejected {
                            project_id,
                            message: rejected,
                        };
                        host.send(crate::builder::runs::EVENT_RUN, update.to_json());
                    }
                }
            }
            Event::BuilderPlay(data) => self.play_builder(&data),
            Event::MediaImport(data) => self.import_media(&data),
            Event::MediaImportReply(reply) => {
                if reply["error"].is_object() {
                    eprintln!(
                        "ADA: {} rejected: {}",
                        crate::builder::media::COMMAND,
                        reply["error"]["message"]
                    );
                }
                if let Some(host) = &self.nsh {
                    host.send(crate::builder::media::EVENT, reply);
                }
            }
            Event::PlayReply(reply) => {
                let reply = reply.to_json();
                if reply["ok"] == false {
                    eprintln!("ADA: builder.play rejected: {}", reply["error"]);
                }
                if let Some(host) = &self.nsh {
                    host.send(crate::builder::play::REPLY, reply);
                }
            }
            Event::Run(update) => self.apply_run_update(update),
            Event::Errands { action, data } => {
                let Some(host) = &self.nsh else { return };
                let projects: Vec<(String, String)> = self
                    .data
                    .projects
                    .iter()
                    .map(|project| (project.id.as_str().to_owned(), project.folder.clone()))
                    .collect();
                let events = host.events.clone();
                let emit: crate::errands::Emit = Arc::new(move |name, data| {
                    let _ = events.unbounded_send(Event::Chat { name, data });
                });
                crate::errands::handle(action, data, &projects, emit);
            }
            Event::IntegrationCheck(data) => self.check_integration(&data),
            Event::IntegrationAction(data) => self.run_integration_action(&data),
            Event::JevTest => self.test_jev(),
            Event::JevModels(data) => self.jev_models(&data),
            Event::JevStatus(status) => {
                eprintln!(
                    "ADA: jev probe: {} {}",
                    if status.ok { "ok" } else { "failed" },
                    status.provider.as_deref().unwrap_or("-")
                );
                if let Some(host) = &self.nsh {
                    host.send(crate::jev::EVENT, status.to_json());
                }
            }
            Event::JevModelsReply(reply) => {
                if let Some(host) = &self.nsh {
                    host.send(crate::jev::MODELS_EVENT, reply);
                }
            }
            Event::Integration { id, check } => {
                eprintln!(
                    "ADA: integration check: {} {}",
                    id.as_str(),
                    check.state.as_str()
                );
                if let Some(host) = &self.nsh {
                    host.send(
                        crate::integrations::STATUS,
                        crate::integrations::event_json(id, &check),
                    );
                }
                self.data.integrations.insert(id.as_str().to_owned(), check);
                self.send_snapshot();
            }
            Event::IntegrationActionResult(reply) => {
                if let Some(host) = &self.nsh {
                    host.send(crate::integrations::ACTION, reply.to_json());
                    if let Some((id, check)) = reply.refreshed {
                        host.send(
                            crate::integrations::STATUS,
                            crate::integrations::event_json(id, &check),
                        );
                        self.data.integrations.insert(id.as_str().to_owned(), check);
                    }
                }
            }
            Event::Mutation { action, data } => self.mutate(action, data),
            Event::SettingsImport => self.pick_settings_import(),
            Event::SettingsImported(result) => self.import_settings(result),
            Event::SettingsExport => self.pick_settings_export(),
            Event::SettingsExported(value) => {
                if let Some(host) = &self.nsh {
                    host.send(crate::settings::SETTINGS_EXPORTED, value);
                }
            }
            Event::Panel { action, data } => {
                let (name, reply) = panel::answer(&mut self.data, action, data);
                if let Some(host) = &self.nsh {
                    host.send(name, reply);
                }
                if action == panel::STATE {
                    let state = self.data.panel.clone();
                    self.adopt_panel_state(state);
                }
                self.send_layout();
            }
            Event::PluginPanel { action, data } => {
                let Some(host) = &self.nsh else { return };
                let events = host.events.clone();
                let emit: crate::plugins::panel::Emit = Arc::new(move |name, data| {
                    let _ = events.unbounded_send(Event::Chat { name, data });
                });
                crate::plugins::panel::handle(action, data, self.panel_job(), emit);
            }
            Event::PluginPage { action, data } => {
                let Some(host) = &self.nsh else { return };
                let events = host.events.clone();
                let emit: crate::plugins::page::Emit = Arc::new(move |value, changed| {
                    let _ = events.unbounded_send(Event::PluginPageReply { value, changed });
                });
                crate::plugins::page::handle(action, data, self.page_job(), emit);
            }
            Event::PluginServer { action, data } => {
                let Some(host) = &self.nsh else { return };
                let events = host.events.clone();
                let emit: crate::plugins::server::Emit = Arc::new(move |value| {
                    let _ = events.unbounded_send(Event::Chat {
                        name: crate::plugins::server::REPLY,
                        data: value,
                    });
                });
                crate::plugins::server::handle(action, data, self.server_job(), emit);
            }
            Event::PluginPageReply { value, changed } => {
                if let Some(host) = &self.nsh {
                    host.send(crate::plugins::page::REPLY, value);
                }
                if changed && self.data.refresh_plugins(self.plugins.as_deref()) {
                    self.send_plugins();
                }
            }
            Event::Sessions { action, data } => {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()
                    .and_then(|d| i64::try_from(d.as_millis()).ok())
                    .unwrap_or(0);
                let (reply, changed) = crate::sessions::answer(&self.data, action, data, now);
                if changed {
                    eprintln!("ADA: {action} changed the database");
                    self.refresh();
                }
                if let Some(host) = &self.nsh {
                    host.send(crate::sessions::REPLY, reply);
                }
            }
            Event::BrandGlyphs(_data) => {
                let Some(host) = &self.nsh else { return };
                let data_dir = self.data.data_dir.clone();
                host.send(
                    crate::brand_glyphs::COMMAND,
                    crate::brand_glyphs::catalog_event(&data_dir),
                );
                let events = host.events.clone();
                let emit: crate::brand_glyphs::Emit = Arc::new(move |name, data| {
                    let _ = events.unbounded_send(Event::Chat { name, data });
                });
                self.brand_glyphs.ensure_refresh(data_dir, emit);
            }
        }
    }

    /// Validates a patch against `panel.state`, stores it and answers the views with
    /// `ada.panel.state`. The layout follows, because an open dock takes room from the centre.
    fn apply_panel_patch(&mut self, patch: PanelPatch) -> bool {
        let next = match self.data.panel.patched(&patch) {
            Ok(next) => next,
            Err(error) => {
                eprintln!("ADA: dock change rejected: {error}");
                return false;
            }
        };
        let saved = match &self.data.store {
            Some(store) => next.save(store, panel::now_ms()),
            None => Err(panel::PanelError::Rejected(
                "the database is unavailable, so nothing can be saved".into(),
            )),
        };
        if let Err(error) = saved {
            eprintln!("ADA: dock change not stored: {error}");
            return false;
        }
        self.data.panel_stored = true;
        self.adopt_panel_state(next);
        self.send_panel_state();
        self.send_layout();
        true
    }

    /// Makes `next` the panel state everywhere: the shell's data and the geometry.
    fn adopt_panel_state(&mut self, next: PanelState) {
        self.last_active = remember_last_active(
            self.data.panel.active.as_deref(),
            next.active.as_deref(),
            self.last_active.clone(),
        );
        self.dock_open = Some(next.active.is_some());
        self.data.panel = next;
    }

    /// `Ctrl+Shift+B` / `Ctrl+Alt+B`: the rail's toggle, from the keyboard. Closing collapses the
    /// dock; reopening shows the first pinned panel, else the last one open, else the browser.
    pub(crate) fn toggle_dock(&mut self) {
        let closing = self.data.panel.active.is_some();
        let mut patch = PanelPatch::default();
        patch.active = Some(if closing {
            None
        } else {
            Some(reopen_target(&self.data.panel, self.last_active.as_deref()))
        });
        self.apply_panel_patch(patch);
    }

    /// `Ctrl+Alt+P`: pin or unpin the open panel, the rail's dot from the keyboard.
    pub(crate) fn pin_open_panel(&mut self) {
        let Some(active) = self.data.panel.active.clone() else {
            return;
        };
        let patch = pin_patch(&self.data.panel, &active);
        self.apply_panel_patch(patch);
    }

    /// `Ctrl+Alt+Left/Right`: one step narrower or wider (`panel::STEP`), inside the stored range.
    pub(crate) fn nudge_dock(&mut self, steps: i32) {
        let Some(width) = panel::nudged(self.data.panel.width, steps) else {
            return;
        };
        let mut patch = PanelPatch::default();
        patch.width = Some(width);
        self.apply_panel_patch(patch);
    }

    /// Refreshes provider model ids and metadata on its own thread at startup (never blocking the
    /// UI). `models::refresh_all` skips key-required providers without a stored key (and the local
    /// engine without an endpoint), so startup never touches the network for them. The cache is
    /// reloaded and the snapshot resent when the worker reports back.
    fn refresh_models_on_startup(&self) {
        let Some(host) = &self.nsh else { return };
        let events = host.events.clone();
        let settings = self.data.effective_settings();
        let keyring = self.data.providers.worker_keyring().ok();
        let data_dir = self.data.data_dir.clone();
        let spawned = std::thread::Builder::new()
            .name("ada-models-refresh".into())
            .spawn(move || {
                let _ = crate::models::refresh_all(
                    &settings,
                    keyring.as_deref(),
                    &data_dir,
                    false,
                );
                let _ = events.unbounded_send(Event::ProviderModels);
            });
        if let Err(error) = spawned {
            eprintln!("ADA: models refresh not started: {error}");
        }
    }

    /// Runs the local non-secret CLI route probe (`opencode --version`) on its own worker thread
    /// (bounded; fail-closed) so neither the render loop nor the snapshot ever spawns a process.
    /// Result: booleans only.
    fn refresh_cli_sessions(&self) {
        let Some(host) = &self.nsh else { return };
        let events = host.events.clone();
        let spawned = std::thread::Builder::new()
            .name("ada-cli-sessions".into())
            .spawn(move || {
                let sessions = crate::providers::probe_cli_sessions();
                let _ = events.unbounded_send(Event::CliSessions(sessions));
            });
        if let Err(error) = spawned {
            eprintln!("ADA: CLI route probe not started: {error}");
        }
    }

    /// Runs platform/engine/toolchain/agent/REA detection on its own worker thread; the answer
    /// comes back as [`Event::Detection`] and refreshes `snapshot.detection` without blocking
    /// the UI thread (rule 45).
    fn probe_detection_on_startup(&self) {
        self.request_detection_refresh();
    }

    /// Starts a worker that refreshes `runtime_env` and re-probes platform/engine/toolchain/agent/
    /// REA detection when no probe is in flight; while one runs, the request is coalesced into one
    /// follow-up pass. The answer travels as [`Event::Detection`] without blocking the UI thread.
    fn request_detection_refresh(&self) {
        if !self.detection_refresh.request() {
            return;
        }
        let Some(host) = &self.nsh else {
            self.detection_refresh.abort();
            return;
        };
        let events = host.events.clone();
        let gate = self.detection_refresh.clone();
        let store = self.data.data_dir.join("engines");
        let spawned = std::thread::Builder::new()
            .name("ada-detection-refresh".into())
            .spawn(move || loop {
                let _ = crate::runtime_env::refresh();
                let _ = events.unbounded_send(Event::GameAssetsRefresh);
                let detection = crate::detection::probe(&store);
                let _ = events.unbounded_send(Event::Detection(detection));
                if !gate.finish_pass() {
                    break;
                }
            });
        if let Err(error) = spawned {
            self.detection_refresh.abort();
            eprintln!("ADA: detection refresh not started: {error}");
        }
    }

    /// Refreshes local game-asset detection through the native Sculta status source (which owns
    /// its resolver, sandboxed handshake and status cache/refresh policy). The resulting
    /// `sculta.status` event updates the snapshot and triggers a bounded Blender probe.
    fn refresh_game_assets(&self) {
        let Some(host) = &self.nsh else { return };
        let events = host.events.clone();
        let emit: crate::sculta::Emit = Arc::new(move |name, data| {
            let _ = events.unbounded_send(Event::Chat { name, data });
        });
        self.sculta.handle(
            &self.data.projects,
            &self.data.effective_settings(),
            &self.data.data_dir,
            crate::sculta::STATUS,
            Value::Null,
            &emit,
        );
    }

    /// Coalesced bounded Blender probe on a worker thread; publishes the per-field result through
    /// `Event::GameAssetsBlender` without spawning on the render/snapshot path.
    fn probe_blender_detection(&self) {
        if !self.blender_probe.request() {
            return;
        }
        let Some(host) = &self.nsh else {
            self.blender_probe.abort();
            return;
        };
        let events = host.events.clone();
        let gate = self.blender_probe.clone();
        let spawned = std::thread::Builder::new()
            .name("ada-blender-probe".into())
            .spawn(move || loop {
                let blender = crate::runtime_env::detect_blender_on_host();
                let _ = events.unbounded_send(Event::GameAssetsBlender(blender));
                if !gate.finish_pass() {
                    break;
                }
            });
        if spawned.is_err() {
            self.blender_probe.abort();
        }
    }

    /// The context wave-4 and health worker commands need, read on the shell thread.
    fn wave4_ctx(&self) -> crate::wave4::Ctx {
        crate::wave4::Ctx {
            settings: self.data.effective_settings(),
            keyring: self.data.providers.worker_keyring(),
            database: self.data.database_path.clone(),
            data_dir: self.data.data_dir.clone(),
            projects: self.data.projects.clone(),
            model_catalog: self.data.model_catalog.clone(),
            credential_store: self.data.providers.credential_store(),
        }
    }

    /// After a successful install/verify: re-emit tooling status and refresh runtime health on
    /// their own worker threads so Settings/Integrations update without waiting for a restart.
    fn refresh_capability_views(&self, name: &str, data: &Value) {
        let Some(host) = &self.nsh else { return };
        let events = host.events.clone();
        let emit: crate::wave4::Emit = Arc::new(move |name: &'static str, payload: Value| {
            let _ = events.unbounded_send(Event::Chat { name, data: payload });
        });
        crate::wave4::handle(
            crate::tooling::TOOLING_STATUS,
            json!({}),
            self.wave4_ctx(),
            emit.clone(),
        );
        let health_data = if name == crate::tooling::SPECIALIST_INSTALL {
            match data
                .get("runtime")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|runtime| !runtime.is_empty())
            {
                Some(runtime) => json!({ "runtime": runtime }),
                None => json!({}),
            }
        } else {
            json!({})
        };
        crate::health::handle(
            crate::health::RUNTIME_REFRESH,
            health_data,
            self.wave4_ctx(),
            emit,
        );
    }

    /// Runs the launch-time retention prune on its own thread. It opens a second store connection
    /// (WAL, so it does not disturb the shell's reads), applies the saved window only when
    /// `autoDeleteEnabled` is on, and asks the shell to reload its snapshot when rows changed.
    /// A closed database or a failed prune is only traced; startup goes on.
    fn prune_retention_on_startup(&self) {
        let path = self.data.database_path.clone();
        let settings = self.data.effective_settings();
        let events = self.nsh.as_ref().map(|host| host.events.clone());
        std::thread::spawn(move || {
            let run = ada_store::Store::open(&path)
                .and_then(|store| {
                    crate::sessions::auto_prune_store(
                        &store,
                        &settings,
                        crate::builder::runs::now_ms(),
                    )
                });
            match run {
                Ok(0) => {}
                Ok(done) => {
                    eprintln!("ADA retention: {done} finished task(s) pruned at start-up");
                    if let Some(events) = events {
                        let _ = events.unbounded_send(Event::Refresh);
                    }
                }
                Err(error) => eprintln!("ADA retention: start-up prune skipped: {error}"),
            }
        });
    }

    /// Runs the `builder.backend.*` command `action` on its own thread; the answer comes back as
    /// [`Event::Backend`]. A command refused (another one still running, no platform) is only
    /// logged.
    fn backend_command(&self, action: &str, data: &serde_json::Value) {
        let Some(host) = &self.nsh else { return };
        let events = host.events.clone();
        let deliver: crate::builder::backend::Deliver = std::sync::Arc::new(move |status| {
            let _ = events.unbounded_send(Event::Backend(status));
        });
        if let Err(error) = self.backends.post(
            &self.data.effective_settings(),
            Some(&self.data.database_path),
            action,
            data,
            deliver,
        ) {
            eprintln!("ADA: {action} rejected: {error}");
        }
    }

    /// Runs a `builder.start|cancel|runs` post. `builder.runs` is a read of the store and is
    /// answered here; a build or a cancel runs on a worker thread and answers with
    /// [`Event::Run`]. The `Some` is why the post was refused.
    fn run_command(
        &self,
        action: &str,
        data: &serde_json::Value,
    ) -> Option<String> {
        let host = self.nsh.as_ref()?;
        if action == crate::builder::runs::RUNS {
            let reply = match &self.data.store {
                Some(store) => crate::builder::runs::runs_event(store, data),
                None => Err("the database is unavailable".into()),
            };
            return match reply {
                Ok(event) => {
                    host.send(crate::builder::runs::EVENT_RUNS, event);
                    None
                }
                Err(error) => Some(error),
            };
        }
        let events = host.events.clone();
        let deliver: crate::builder::runs::Deliver = std::sync::Arc::new(move |update| {
            let _ = events.unbounded_send(Event::Run(update));
        });
        let settings = self.data.effective_settings();
        let env = crate::builder::runs::Env {
            database: &self.data.database_path,
            projects: &self.data.projects,
            settings: &settings,
            deliver,
            keyring: self.data.providers.worker_keyring().ok(),
        };
        self.runs.post(&env, action, data).err()
    }

    /// Starts a `builder.play` on its own thread; every answer, a refusal included, comes back as
    /// [`Event::PlayReply`].
    fn play_builder(&self, data: &serde_json::Value) {
        let Some(host) = &self.nsh else { return };
        let events = host.events.clone();
        let deliver: crate::builder::play::Deliver = std::sync::Arc::new(move |reply| {
            let _ = events.unbounded_send(Event::PlayReply(reply));
        });
        let env = crate::builder::play::Env {
            projects: &self.data.projects,
            deliver,
            opener: None,
        };
        self.plays.post(&env, data);
    }

    /// Runs a `builder.media.import` post on its own thread; every answer, a refusal included, comes
    /// back as [`Event::MediaImportReply`]. The folder is the one the shell recorded for the
    /// project; the module itself validates every path against it.
    fn import_media(&self, data: &serde_json::Value) {
        let Some(host) = &self.nsh else { return };
        let project_id = data["projectId"].as_str().unwrap_or("").to_owned();
        let folder = self
            .data
            .projects
            .iter()
            .find(|project| project.id.as_str() == project_id)
            .map(|project| project.folder.trim())
            .filter(|folder| !folder.is_empty())
            .map(PathBuf::from);
        let events = host.events.clone();
        let deliver = move |reply: serde_json::Value| {
            let _ = events.unbounded_send(Event::MediaImportReply(reply));
        };
        if !self
            .media_imports
            .start(project_id, folder, data.clone(), deliver)
        {
            eprintln!(
                "ADA: {} not started (already running)",
                crate::builder::media::COMMAND
            );
        }
    }

    /// Shows what a worker reported: the event goes to the views, the run becomes the one shown
    /// for its project, and when it started or ended the list of runs is read again.
    fn apply_run_update(&mut self, update: crate::builder::runs::Update) {
        if let Some(host) = &self.nsh {
            host.send(crate::builder::runs::EVENT_RUN, update.to_json());
        }
        let live = match update {
            crate::builder::runs::Update::Rejected {
                project_id,
                message,
            } => {
                if !project_id.is_empty() {
                    self.data.live_rejects.insert(project_id, message);
                }
                return;
            }
            crate::builder::runs::Update::Run(live) => live,
        };
        let project_id = live.run.project_id.clone();
        // A real run supersedes any refusal kept for the project.
        self.data.live_rejects.remove(&project_id);
        let changed = self.data.live_runs.get(&project_id).is_none_or(|before| {
            (&before.run.id, before.run.status) != (&live.run.id, live.run.status)
        });
        self.data.live_runs.insert(project_id.clone(), live);
        if !changed {
            return;
        }
        let Some(store) = &self.data.store else {
            return;
        };
        match store.builder_runs().recent_runs(crate::builder::runs::RUNS_LIMIT) {
            Ok(runs) => self.data.runs = runs,
            Err(error) => eprintln!("ADA: cannot read the runs: {error}"),
        }
        let listing = crate::builder::runs::runs_event(
            store,
            &serde_json::json!({ "projectId": project_id }),
        );
        if let (Some(host), Ok(event)) = (&self.nsh, listing) {
            host.send(crate::builder::runs::EVENT_RUNS, event);
        }
    }

    /// Recomputes `integrations["rea"]` from the shared REA probe off the shell thread after an
    /// `ada.tooling.install` or `ada.tooling.verify` for `rea` ends, whatever its result. The
    /// answer travels through [`Event::Integration`] (status event plus fresh snapshot).
    fn refresh_rea_integration(&self) {
        let Some(host) = &self.nsh else { return };
        let events = host.events.clone();
        let deliver: crate::integrations::Deliver = std::sync::Arc::new(move |id, check| {
            let _ = events.unbounded_send(Event::Integration { id, check });
        });
        let spawned = std::thread::Builder::new()
            .name("ada-rea-refresh".into())
            .spawn(move || {
                let check = crate::integrations::check_rea();
                deliver(crate::integrations::Id::Rea, check);
            });
        if let Err(error) = spawned {
            eprintln!("ADA: REA integration refresh not started: {error}");
        }
    }

    /// Starts the check an `integrations.check` post names, on its own thread; the answer comes
    /// back as [`Event::Integration`]. A check of the same id already running absorbs the request.
    fn check_integration(&self, data: &serde_json::Value) {
        let Some(host) = &self.nsh else { return };
        let Some(id) = crate::integrations::parse_id(data) else {
            eprintln!("ADA: integrations.check rejected: unknown integration id");
            return;
        };
        let events = host.events.clone();
        let deliver: crate::integrations::Deliver = std::sync::Arc::new(move |id, check| {
            let _ = events.unbounded_send(Event::Integration { id, check });
        });
        let inputs = crate::integrations::Inputs {
            ida_token: data["token"].as_str().map(str::to_owned),
            settings: self.data.effective_settings(),
            keyring: self.data.providers.worker_keyring(),
        };
        if !self.checker.start(id, inputs, deliver) {
            eprintln!("ADA: integration check {} already running", id.as_str());
        }
    }

    /// Runs an `integrations.action` post on a worker thread and answers with `integrations.action`
    /// plus a refreshed `integrations.status`.
    fn run_integration_action(&self, data: &serde_json::Value) {
        let Some(host) = &self.nsh else { return };
        let req = match crate::integrations::ActionRequest::parse(data) {
            Ok(req) => req,
            Err(error) => {
                host.send(
                    crate::integrations::ACTION,
                    serde_json::json!({
                        "requestId": data.get("requestId").cloned().unwrap_or(serde_json::Value::Null),
                        "id": data.get("id").and_then(serde_json::Value::as_str).unwrap_or(""),
                        "action": data.get("action").and_then(serde_json::Value::as_str).unwrap_or(""),
                        "ok": false,
                        "error": error,
                    }),
                );
                return;
            }
        };
        let events = host.events.clone();
        let deliver: crate::integrations::DeliverAction = std::sync::Arc::new(move |reply| {
            let _ = events.unbounded_send(Event::IntegrationActionResult(reply));
        });
        let inputs = crate::integrations::Inputs {
            ida_token: data["token"].as_str().map(str::to_owned),
            settings: self.data.effective_settings(),
            keyring: self.data.providers.worker_keyring(),
        };
        if !crate::integrations::spawn_action(req, inputs, deliver) {
            eprintln!("ADA: integrations.action failed to spawn worker thread");
        }
    }

    /// Starts the TypeSafe/Jev probe an `integrations.jev.test` post asks for, on its own thread;
    /// the answer comes back as [`Event::JevStatus`]. A probe already in flight absorbs the press.
    fn test_jev(&self) {
        let Some(host) = &self.nsh else { return };
        let events = host.events.clone();
        let deliver: crate::jev::Deliver = std::sync::Arc::new(move |status| {
            let _ = events.unbounded_send(Event::JevStatus(status));
        });
        let inputs = crate::jev::Inputs {
            settings: self.data.effective_settings(),
            keyring: self.data.providers.worker_keyring(),
        };
        if let Err(error) = self.jev.post(inputs, deliver) {
            eprintln!("ADA: integrations.jev.test rejected: {error}");
        }
    }

    /// Lists FreeLLMAPI's decision models on a worker thread for `integrations.jev.models`; the
    /// answer comes back as [`Event::JevModelsReply`] and never blocks the UI.
    fn jev_models(&self, data: &serde_json::Value) {
        let Some(host) = &self.nsh else { return };
        let events = host.events.clone();
        let settings = self.data.effective_settings();
        let keyring = self.data.providers.worker_keyring();
        let provider = data
            .get("provider")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|provider| !provider.is_empty())
            .unwrap_or("freellmapi")
            .to_owned();
        let fallback_provider = provider.clone();
        let spawned = std::thread::Builder::new()
            .name("jev-models".into())
            .spawn(move || {
                let reply = crate::jev::decision_models(&settings, &provider, &keyring);
                let _ = events.unbounded_send(Event::JevModelsReply(reply.to_json()));
            });
        if let Err(error) = spawned {
            eprintln!("ADA: integrations.jev.models could not start: {error}");
            let _ = host.events.unbounded_send(Event::JevModelsReply(serde_json::json!({
                "provider": fallback_provider,
                "models": [],
                "error": format!("FreeLLMAPI: cannot start the model request: {error}"),
            })));
        }
    }

    /// Stops the NSH engine and shows why, in plain text.
    pub(crate) fn fail(&mut self, reason: String) {
        debug::event(Subsystem::Views, Level::Error, Diagnostic::StartupFailed);
        eprintln!("ADA: NSH views unavailable ({reason})");
        if let Some(host) = self.nsh.take() {
            host.stop_terminals();
            host.stop_view();
        }
        #[cfg(not(target_os = "linux"))]
        self.window.set_event_sink(None);
        self.window.clear_views();
        self.window.show_failure(&reason);
        self.failure = Some(reason);
    }

    /// Runs a write the views asked for. On success the data is reloaded (never re-imported) and
    /// a fresh snapshot goes out first, so the `ada.mutation` result that follows can already name
    /// rows the views have. Provider failures also send a snapshot with current keyring status.
    fn mutate(&mut self, action: &'static str, data: serde_json::Value) {
        if action == crate::message_context::COMMAND {
            crate::watch::mark_self_write();
            let reply = crate::message_context::save(self.data.store.as_ref(), data);
            if let Some(host) = &self.nsh {
                host.send(crate::message_context::EVENT, reply);
            }
            return;
        }
        crate::watch::mark_self_write();
        let change = task_permission_change(action, &data);
        let result = self.data.run_command(action, data);
        self.schedule_project_spec(action, &result);
        notify_task_permission_change(change, &result, |task_id, mode| {
            if let Some(host) = &self.nsh {
                host.permission_mode_changed(&task_id, mode);
            }
        });
        self.finish_mutation(action, result);
    }

    /// After a successful `ada.project.create` or `ada.task.create`, reserves the project's Spec
    /// slot and runs the generation on its own worker thread, so neither the response nor the
    /// mutation reload ever waits for the model. Skipped when `docs/spec.md` already exists or a
    /// generation is already in progress for that project.
    fn schedule_project_spec(
        &self,
        action: &'static str,
        result: &Result<crate::commands::Outcome, crate::commands::CommandError>,
    ) {
        let Ok(outcome) = result else { return };
        let Some((project_id, task_id)) = crate::intent::auto_spec_target(action, outcome) else {
            return;
        };
        let Some(job) = crate::intent::plan_auto_spec(
            self.data.store.as_ref(),
            &self.data.projects,
            &project_id,
            task_id.as_deref(),
        ) else {
            return;
        };
        let Some(host) = &self.nsh else {
            crate::snapshot::spec_generation_end(self.data.store.as_ref(), &project_id, None);
            return;
        };
        let events = host.events.clone();
        let settings = self.data.effective_settings();
        let keyring = self.data.providers.worker_keyring();
        let database_path = self.data.database_path.clone();
        let spawned_project = project_id.clone();
        let spawned_task = task_id.clone();
        let spawned = std::thread::Builder::new()
            .name("ada-project-spec-auto".into())
            .spawn(move || {
                let payload =
                    crate::intent::run_auto_spec(&job, &settings, keyring, &database_path);
                let _ = events.unbounded_send(Event::Chat {
                    name: crate::intent::SPEC,
                    data: payload,
                });
            });
        if let Err(error) = spawned {
            eprintln!("ADA: automatic spec generator not started: {error}");
            let payload = crate::intent::auto_spec_failure(
                self.data.store.as_ref(),
                &spawned_project,
                spawned_task.as_deref(),
                &format!("Cannot start the spec generator: {error}"),
            );
            host.send(crate::intent::SPEC, payload);
        }
    }

    /// Opens the settings import dialog on its own thread; the document comes back as
    /// [`Event::SettingsImported`], so neither the shell nor the views wait for a person (or for a
    /// portal that is not there).
    fn pick_settings_import(&self) {
        let Some(host) = &self.nsh else { return };
        let events = host.events.clone();
        let deliver: crate::settings::Imported = std::sync::Arc::new(move |result| {
            let _ = events.unbounded_send(Event::SettingsImported(result));
        });
        crate::settings::spawn_import(deliver);
    }

    /// Opens the settings save dialog on its own thread with the effective settings document; the
    /// reply comes back as [`Event::SettingsExported`] and is forwarded as `ada.settings.exported`.
    fn pick_settings_export(&self) {
        let Some(host) = &self.nsh else { return };
        let events = host.events.clone();
        let deliver: crate::settings::Exported = std::sync::Arc::new(move |value| {
            let _ = events.unbounded_send(Event::SettingsExported(value));
        });
        crate::settings::spawn_export(self.data.effective_settings(), deliver);
    }

    /// Applies what the import dialog read, through the same path as `ada.settings.save`: a fresh
    /// snapshot and then the `ada.mutation` answer. A cancel is answered as such and writes nothing.
    fn import_settings(
        &mut self,
        result: Result<Option<serde_json::Value>, crate::commands::CommandError>,
    ) {
        match result {
            Ok(Some(document)) => {
                crate::watch::mark_self_write();
                let result = self
                    .data
                    .run_command(crate::settings::SETTINGS_IMPORT, document);
                self.finish_mutation(crate::settings::SETTINGS_IMPORT, result);
            }
            Ok(None) => {
                if let Some(host) = &self.nsh {
                    host.send(
                        nsh::MUTATION,
                        json!({
                            "ok": true,
                            "cancelled": true,
                            "action": crate::settings::SETTINGS_IMPORT,
                            "id": crate::settings::SETTINGS_KEY,
                            "label": "settings",
                            "projectId": null,
                            "createdFolder": null,
                        }),
                    );
                }
            }
            Err(error) => {
                self.finish_mutation(crate::settings::SETTINGS_IMPORT, Err(error));
            }
        }
    }

    fn pipeline_store(&self) -> Result<(&ada_store::Store, crate::commands::Env<'_>), crate::commands::CommandError> {
        let store = self.data.store.as_ref().ok_or_else(|| {
            crate::commands::CommandError::Rejected("The database is unavailable.".into())
        })?;
        Ok((store, crate::commands::Env::live(&self.data.data_dir)?))
    }

    fn pipeline_task_started(&mut self, id: &ada_domain::TaskId) {
        use crate::pipeline::{self, RunStatus, StageStatus};
        let Some(run) = self.data.pipelines.iter().find(|run| run.status == RunStatus::Running
            && run.current().is_some_and(|stage| {
                stage.status == StageStatus::Working && stage.task_id.as_ref() == Some(id)
            })) else { return };
        let Some(store) = self.data.store.as_ref() else { return };
        match pipeline::task_started(store, &run.id, id) {
            Ok(true) => self.refresh(),
            Ok(false) => {}
            Err(error) => eprintln!("ADA: pipeline task {id}: {error}"),
        }
    }

    fn pipeline_task_finished(&mut self, id: &ada_domain::TaskId, error: Option<&str>) {
        use crate::pipeline::{self, RunStatus, StageStatus};
        let Some(run) = self.data.pipelines.iter().find(|run| run.status == RunStatus::Running
            && run.current().is_some_and(|stage| {
                stage.status == StageStatus::Working && stage.task_id.as_ref() == Some(id)
            })) else { return };

        let transition = (|| {
            let (store, env) = self.pipeline_store()?;
            let Some(result) = pipeline::task_error(store, id, error)? else { return Ok(None) };
            pipeline::task_finished(store, &env, &run.id, id, result).map(Some)
        })();
        match transition {
            Ok(Some(job)) => {
                self.refresh();
                if let Some(job) = job && let Some(host) = &self.nsh {
                    let events = host.events.clone();
                    std::thread::spawn(move || {
                        let _ = events.unbounded_send(Event::PipelineGate(job.run()));
                    });
                }
            }
            Ok(None) => {}
            Err(error) => eprintln!("ADA: pipeline task {id}: {error}"),
        }
    }

    fn start_pipeline_task(&mut self, run_id: &str) {
        use crate::pipeline::{RunStatus, StageStatus};
        let Some(task_id) = self.data.pipelines.iter().find(|run| run.id == run_id && run.status == RunStatus::Running)
            .and_then(|run| run.current())
            .filter(|stage| stage.status == StageStatus::Working)
            .and_then(|stage| stage.task_id.clone())
        else { return };
        match self.data.tasks.iter().find(|task| task.id == task_id) {
            Some(task) if task.state == ada_domain::TaskState::Done => {
                self.pipeline_task_finished(&task_id, None);
            }
            Some(task) if task.state == ada_domain::TaskState::Pending => {
                if let Some(host) = &self.nsh {
                    host.start_task(task);
                }
            }
            _ => {}
        }
    }

    /// Ends a write: requests a reload, and once it is applied sends the snapshot and the
    /// `ada.mutation` answer; the write's follow-up work runs after the fresh data is in place.
    fn finish_mutation(
        &mut self,
        action: &'static str,
        result: Result<crate::commands::Outcome, crate::commands::CommandError>,
    ) {
        match result {
            Ok(outcome) => {
                eprintln!("ADA: {action} ok: {}", outcome.id);
                let appearance_changed = crate::settings::replaces_document(action);
                let endpoints = appearance_changed
                    .then(|| crate::assets::diagnostic_endpoints(&self.data.effective_settings()));
                let outcome_id = outcome.id.clone();
                let message = json!({
                    "ok": true,
                    "action": outcome.action,
                    "id": outcome.id,
                    "label": outcome.label,
                    "projectId": outcome.project_id,
                    "createdFolder": outcome.created_folder.map(|p| p.display().to_string()),
                    "path": outcome.path.map(|p| p.display().to_string()),
                });
                let appearance_action = matches!(
                    action,
                    crate::pipeline::START | crate::pipeline::ADVANCE
                );
                let task_error = match action {
                    crate::commands::TASK_CANCEL => Some("The task was cancelled."),
                    crate::commands::TASK_DELETE => Some("The task was deleted."),
                    _ => None,
                };
                let callback = move |shell: &mut Shell| {
                    if let Some(before) = endpoints {
                        let settings = shell.data.effective_settings();
                        if before != crate::assets::diagnostic_endpoints(&settings) {
                            crate::assets::diagnostic_probes(&settings);
                        }
                        crate::engine_lifecycle::shared().refresh(&settings);
                        shell.apply_appearance();
                        shell.send_layout();
                    }
                    if appearance_action {
                        shell.start_pipeline_task(&outcome_id);
                    }
                    if let Some(error) = task_error
                        && let Ok(id) = ada_domain::TaskId::new(&outcome_id)
                    {
                        shell.pipeline_task_finished(&id, Some(error));
                    }
                    if let Some(host) = &shell.nsh {
                        host.send(nsh::MUTATION, message);
                    }
                };
                self.request_refresh(Some(Box::new(callback)));
            }
            Err(error) => {
                if crate::providers::is_command(action) {
                    self.send_snapshot();
                }
                eprintln!("ADA: {action} rejected: {error}");
                let message = json!({
                    "ok": false,
                    "action": action,
                    "error": error.to_string(),
                    "field": error.field(),
                });
                if let Some(host) = &self.nsh {
                    host.send(nsh::MUTATION, message);
                }
            }
        }
    }

    /// Applies the Appearance settings that the shell can change live: the palette of the NSH views,
    /// the corner radius, the monospace family, the root font scale and the locale.
    fn apply_appearance(&mut self) {
        let next = Look::from_startup_settings(&self.data.effective_settings());
        if next == self.look {
            return;
        }
        theme::apply(&next);
        if let Some(host) = &self.nsh {
            host.apply_look(&next);
        }
        eprintln!(
            "ADA: appearance applied: theme={} font={}px radius={}px mono={} density={}",
            next.theme_id,
            next.font_size,
            next.corner_radius,
            next.mono_font,
            if next.compact {
                "compact"
            } else {
                "comfortable"
            }
        );
        let language = nsh::start_locale(&next.language);
        if let Some(plugins) = &self.plugins {
            plugins.set_language(language.clone());
        }
        self.servers.set_language(language);
        self.look = next;
    }

    fn geometry(&self, window_width: f32) -> Geometry {
        Geometry {
            window_width,
            compact: self.look.compact,
            left_width: self.data.layout.left_width,
            left_collapsed: self.data.layout.left_collapsed,
            right_width: self.data.panel.width,
            dock_visible: self.dock_visible,
            dock_open: dock_is_open(self.dock_open, self.data.panel.active.is_some()),
        }
        .fitted()
    }

    /// Gives the views the widths they draw at (`ada.layout`); the views own the handles and store
    /// the width they end on through `ada.panel.state`.
    fn send_layout(&self) {
        let width = self.window.width();
        let width = if width > 0 {
            width as f32
        } else {
            crate::window::WIDTH
        };
        self.send_layout_for_width(width);
    }

    pub(crate) fn send_layout_for_width(&self, window_width: f32) {
        let Some(host) = &self.nsh else { return };
        let g = self.geometry(window_width);
        let payload = layout_payload(g);
        debug_layout(
            std::env::var_os("ADA_LAYOUT_DEBUG").as_deref() == Some(std::ffi::OsStr::new("1")),
            &g,
            &payload,
        );
        host.send(nsh::LAYOUT, payload);
    }

    /// Tells the views which decorations the window got (`ada.window.chrome`): with `server` the
    /// compositor already draws the bar and the views hide their title bar; with `client` they draw
    /// it and its four posts drive the window.
    fn send_chrome(&mut self) {
        if let Err(error) = crate::platform::desktop::undecorate_window(&self.window) {
            eprintln!("ADA: the window stays decorated: {error}");
        }
        self.chrome = crate::window::chrome(
            self.window.is_decorated(),
            crate::platform::desktop::window_has_frame(&self.window),
        );
        eprintln!("ADA window-chrome: {}", chrome_report(self.chrome, &self.window));
        let Some(host) = &self.nsh else { return };
        host.send(crate::window::CHROME, self.chrome.payload());
    }

    fn snapshot_payload_for(&self, revision: u64) -> Value {
        if let Some(host) = &self.nsh {
            host.set_asset_dirs(&self.data.data_dir, &self.data.projects);
        }
        if let Some(srv) = &self.media_http {
            srv.update_projects(&self.data.projects);
        }
        let mut payload = snapshot::with_media_base_url(
            snapshot::build_open(&self.data, revision, self.open_task_id.as_deref()),
            self.media_http
                .as_ref()
                .map(crate::media_http::MediaHttp::base_url)
                .as_deref(),
        );
        payload["game"] = self.game.snapshot();
        payload
    }

    /// Sends the current snapshot, including messages for the one open task when the views have one.
    /// The revision advances only when the visible snapshot actually changed.
    fn send_snapshot(&mut self) {
        let sent = {
            let Some(host) = &self.nsh else { return };
            let payload = self.snapshot_payload_for(self.revision + 1);
            host.send(nsh::SNAPSHOT, payload)
        };
        if sent {
            self.revision += 1;
        }
    }

    /// Sends the `plugins` host event when the installed-plugin list differs from the last one the
    /// views got (the legacy push `plugins`).
    fn send_plugins(&mut self) {
        let text = serde_json::to_string(&self.data.plugins).unwrap_or_default();
        if text == self.last_plugins {
            return;
        }
        let payload = json!({ "plugins": self.data.plugins });
        self.last_plugins = text;
        let repaired = self.repair_panel_state();
        if let Some(host) = &self.nsh {
            host.send(crate::plugins::panel::EVENT, payload);
        }
        if repaired {
            self.send_panel_state();
            self.send_layout();
        }
    }

    /// Tells the views the panel state the shell holds (`ada.panel.state`), as a repair leaves it.
    fn send_panel_state(&self) {
        let Some(host) = &self.nsh else { return };
        host.send(
            panel::STATE,
            json!({ "ok": true, "state": &self.data.panel, "layout": &self.data.layout }),
        );
    }

    /// Repairs `panel.state` against the registry after the plugin list changed.
    fn repair_panel_state(&mut self) -> bool {
        let panels = panel::registry(&self.data.plugins);
        let next = panel::repaired(&self.data.panel, &panels);
        let changed = next != self.data.panel;
        if changed {
            if let Some(store) = &self.data.store {
                match next.save(store, panel::now_ms()) {
                    Ok(()) => self.data.panel_stored = true,
                    Err(error) => eprintln!("ADA: panel state not stored: {error}"),
                }
            }
            self.adopt_panel_state(next);
        }
        if self
            .last_active
            .as_deref()
            .is_some_and(|id| !panels.iter().any(|panel| panel.id == id))
        {
            self.last_active = None;
        }
        changed
    }

    /// What one plugin panel post may reach (see [`crate::plugins::panel`]).
    fn panel_job(&self) -> crate::plugins::panel::Job {
        let settings = self.data.effective_settings();
        let language = settings["language"].as_str().unwrap_or("system");
        let projects: Vec<(String, PathBuf)> = self
            .data
            .projects
            .iter()
            .map(|project| {
                (
                    project.id.as_str().to_owned(),
                    PathBuf::from(&project.folder),
                )
            })
            .filter(|(_, folder)| !folder.as_os_str().is_empty())
            .collect();
        let roots = panel_open_roots(&self.data.data_dir, &projects);
        crate::plugins::panel::Job {
            data_dir: self.data.data_dir.clone(),
            database: self.data.database_path.clone(),
            keyring: self.data.providers.worker_keyring().ok(),
            supervisor: self.plugins.clone(),
            servers: Some(self.servers.clone()),
            vnc: Some(self.vnc.clone()),
            language: nsh::start_locale(language).to_owned(),
            projects,
            roots,
        }
    }

    /// What one Plugins page post may reach (see [`crate::plugins::page`]).
    fn page_job(&self) -> crate::plugins::page::Job {
        crate::plugins::page::Job {
            data_dir: self.data.data_dir.clone(),
            database: self.data.database_path.clone(),
            keyring: self.data.providers.worker_keyring().ok(),
            supervisor: self.plugins.clone(),
            servers: Some(self.servers.clone()),
            vnc: Some(self.vnc.clone()),
            services: Some(self.services.clone()),
        }
    }

    /// What one settings-server post may reach (see [`crate::plugins::server`]).
    fn server_job(&self) -> crate::plugins::server::Job {
        crate::plugins::server::Job {
            data_dir: self.data.data_dir.clone(),
            database: self.data.database_path.clone(),
            keyring: self.data.providers.worker_keyring().ok(),
            servers: Some(self.servers.clone()),
        }
    }

    /// Remembers one task and sends a snapshot that carries only that task's messages and events.
    fn open_task(&mut self, data: serde_json::Value) {
        let id = data
            .get("taskId")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        if !self.data.tasks.iter().any(|task| task.id.as_str() == id) {
            eprintln!("ADA: ada.task.open rejected: task does not exist");
            if let Some(host) = &self.nsh {
                host.send(
                    "ada.task.opened",
                    json!({ "ok": false, "taskId": id, "error": "Task does not exist" }),
                );
            }
            return;
        }
        self.open_task_id = Some(id.to_owned());
        let project = self.project_of(id);
        self.hold_project(project);
        self.send_snapshot();
        eprintln!("ADA: ada.task.open {id}");
    }

    /// Releases the open task and its project lock, then refreshes the snapshot.
    fn close_task(&mut self, data: serde_json::Value) {
        let id = data
            .get("taskId")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        if id.is_empty() || self.open_task_id.as_deref() != Some(id) {
            return;
        }
        self.open_task_id = None;
        self.hold_project(None);
        self.send_snapshot();
        eprintln!("ADA: ada.task.close {id}");
    }

    /// The project a loaded task belongs to, as the lock names it.
    fn project_of(&self, task_id: &str) -> Option<String> {
        self.data
            .tasks
            .iter()
            .find(|task| task.id.as_str() == task_id)
            .map(|task| task.project_id.as_str().to_owned())
    }

    /// Keeps the project lock in step with the task on screen (legacy `claims`).
    fn hold_project(&mut self, project: Option<String>) {
        if project == self.locked_project {
            return;
        }
        if let Some(previous) = self.locked_project.take() {
            self.data.locks.release(&previous);
            debug::event(Subsystem::Locks, Level::Info, Diagnostic::Released);
        }
        if let Some(project) = project {
            match self.data.locks.take(&project) {
                Ok(()) => {
                    self.locked_project = Some(project);
                    debug::event(Subsystem::Locks, Level::Info, Diagnostic::Acquired);
                }
                Err(error) => {
                    debug::event(Subsystem::Locks, Level::Error, Diagnostic::LockFailed);
                    eprintln!("ADA: project {project} lock: {error}");
                }
            }
        }
    }

    /// Answers `ada.task.history` with the page of events before the one asked for.
    fn task_history(&mut self, data: serde_json::Value) {
        let result = match &self.data.store {
            Some(store) => crate::task_history::run(store, data.clone()),
            None => Err(crate::commands::CommandError::Rejected(
                "The database is not open.".into(),
            )),
        };
        let reply = result.unwrap_or_else(|error| {
            eprintln!("ADA: {} rejected: {error}", crate::task_history::COMMAND);
            crate::task_history::failure(&data, &error)
        });
        if let Some(host) = &self.nsh {
            host.send(crate::task_history::EVENT, reply);
        }
    }

    /// Requests a coalesced reload: the database, manifest and keyring reads run on the reload
    /// worker thread, and the result is applied on the shell thread when [`Event::Reloaded`]
    /// arrives (`ada.snapshot` follows). Never re-imports the legacy database.
    pub(crate) fn refresh(&mut self) {
        self.request_refresh(None);
    }

    /// Queues a reload and, optionally, a callback to run once a reload that started after this
    /// request has been applied (used by writes so their follow-up sees the new rows).
    fn request_refresh(&mut self, after: Option<Box<dyn FnOnce(&mut Shell)>>) {
        self.reload_seq = self.reload_seq.wrapping_add(1);
        let seq = self.reload_seq;
        if let Some(callback) = after {
            self.after_reload.push((seq, callback));
        }
        let Some(events) = self.nsh.as_ref().map(|host| host.events.clone()) else {
            // No views yet: stage on this thread through the same path and apply.
            let (keyring, backend) = self.data.providers.keyring_parts();
            let staged = AppData::stage_reload(
                &self.data.database_path,
                &self.data.data_dir,
                keyring,
                backend,
            );
            self.apply_reload_outcome(crate::data::ReloadOutcome { seq, staged });
            return;
        };
        let (keyring, backend) = self.data.providers.keyring_parts();
        let job = ReloadJob {
            seq,
            database_path: self.data.database_path.clone(),
            data_dir: self.data.data_dir.clone(),
            keyring,
            backend,
            events,
        };
        if self.reload_tx.is_none() {
            self.reload_tx = spawn_reload_worker();
        }
        let tx = self.reload_tx.clone();
        let failed_job = match tx {
            Some(tx) => tx.send(job).err().map(|error| error.0),
            None => Some(job),
        };
        if let Some(job) = failed_job {
            eprintln!("ADA: reload worker unavailable; reloading inline");
            self.reload_tx = None;
            let staged = AppData::stage_reload(
                &job.database_path,
                &job.data_dir,
                job.keyring,
                job.backend,
            );
            self.apply_reload_outcome(crate::data::ReloadOutcome {
                seq: job.seq,
                staged,
            });
        }
    }

    /// Applies a reload staged by the worker and sends the fresh snapshot (`ada.snapshot`).
    fn apply_reload_outcome(&mut self, outcome: crate::data::ReloadOutcome) {
        debug::event(Subsystem::Store, Level::Info, Diagnostic::Reloaded);
        self.data.apply_reload(outcome.staged);
        let panel = self.data.panel.clone();
        self.adopt_panel_state(panel);
        let plugins_changed = self.data.refresh_plugins(self.plugins.as_deref());
        self.close_to_tray.store(
            tray::close_to_tray_setting(&self.data.effective_settings()),
            Ordering::Relaxed,
        );
        if self
            .open_task_id
            .as_ref()
            .is_some_and(|id| !self.data.tasks.iter().any(|task| task.id.as_str() == id))
        {
            self.open_task_id = None;
        }
        let held = if self.screen == "task" {
            self.open_task_id.as_deref().and_then(|id| self.project_of(id))
        } else {
            None
        };
        self.hold_project(held);
        if self.repair_panel_state() {
            self.send_panel_state();
        }
        self.send_snapshot();
        if plugins_changed {
            self.send_plugins();
        }
        self.send_layout();
        eprintln!("ADA: data reloaded (snapshot #{})", self.revision);
        let (due, remaining): (Vec<_>, Vec<_>) = std::mem::take(&mut self.after_reload)
            .into_iter()
            .partition(|(seq, _)| *seq <= outcome.seq);
        self.after_reload = remaining;
        for (_, callback) in due {
            callback(self);
        }
    }

    /// Asks the views to show a screen.
    pub(crate) fn navigate(&mut self, screen: &str) {
        if let Some(host) = &self.nsh {
            host.send(nsh::NAVIGATE, json!({ "screen": screen }));
        }
    }

    /// The legacy `win.on("close")`: hides to tray when `closeToTray` is enabled and tray is
    /// registered; otherwise quits cleanly.
    pub(crate) fn close(&mut self) {
        if crate::window::closes_to_tray(
            self.close_to_tray.load(Ordering::Relaxed),
            self.quitting.load(Ordering::Relaxed),
            self.tray.registered(),
        ) {
            match crate::platform::desktop::apply_window_action(
                &self.window,
                crate::window::Action::Hide,
            ) {
                Ok(()) => {
                    #[cfg(target_os = "linux")]
                    eprintln!("ADA: window hidden: off the task bar, app running in the tray");
                    #[cfg(not(target_os = "linux"))]
                    eprintln!(
                        "ADA: the views were asked to hide the window; app running in the tray"
                    );
                    return;
                }
                Err(error) => {
                    eprintln!("ADA: the window could not be hidden ({error}); quitting instead");
                }
            }
        }
        self.quit_now();
    }

    /// Releases all background workers, locks, tray, and NSH engine cleanly (idempotent).
    pub(crate) fn cleanup(&mut self) {
        if self.cleaned_up {
            return;
        }
        self.cleaned_up = true;
        crate::engine_lifecycle::shared().begin_close();
        if let Some(host) = self.nsh.take() {
            host.stop_terminals();
            host.stop_view();
        }
        self.runs.close();
        self.sculta.close();
        if let Some(plugins) = &self.plugins {
            plugins.close();
        }
        self.servers.stop_all();
        self.vnc.stop_all();
        self.reload_tx = None;
        if let Some(mut media_http) = self.media_http.take() {
            media_http.stop();
        }
        self.tray.stop();
        if let Some(mut instance) = self.instance.take() {
            instance.stop();
        }
        self.locked_project = None;
        self.data.locks.release_all();
        if let Some(path) = self.relaunch.take() {
            if let Err(error) = crate::appimage_update::spawn_updated(&path) {
                eprintln!("ADA: cannot start the updated AppImage: {error}");
            }
        }
    }

    /// Ends the app for real, whatever `closeToTray`, the tray registration or the window state say.
    fn quit_now(&mut self) {
        self.quitting.store(true, Ordering::Relaxed);
        self.cleanup();
        self.window.quit();
    }

    /// Applies window lifecycle actions on the platform window: GTK 4 on Linux, and on
    /// macOS/Windows the views through `ada.window.action` (a no-op without mounted views, never
    /// an error for the user).
    fn apply_window_actions(&self, actions: &[crate::window::Action]) {
        for action in actions {
            if let Err(error) =
                crate::platform::desktop::apply_window_action(&self.window, *action)
            {
                eprintln!(
                    "ADA: the window could not be {}: {error}",
                    action.past_participle()
                );
            }
        }
    }

    /// Brings the window back: visible, in the task bar and in front.
    pub(crate) fn show_window(&mut self) {
        self.apply_window_actions(crate::window::Action::RESTORE);
    }

    /// One tray entry, run on the main thread.
    pub(crate) fn on_tray_action(&mut self, action: TrayAction) {
        eprintln!("ADA: tray {}", tray_name(action));
        match action {
            TrayAction::Quit => self.quit_now(),
            TrayAction::Open => self.apply_window_actions(action.window_actions()),
            TrayAction::NewProject => {
                self.apply_window_actions(action.window_actions());
                self.navigate(SCREEN_IDS[1]);
                self.send_tray_event(action);
            }
            TrayAction::Settings => {
                self.apply_window_actions(action.window_actions());
                self.navigate(SCREEN_IDS[3]);
                self.send_tray_event(action);
            }
        }
    }

    /// One request from another launch, through the data directory's socket (`crate::instance`).
    /// `Open` only delegates show/focus to the primary window; it never launches a process or
    /// forwards another request back, so a second launch (elevated or not) cannot loop.
    pub(crate) fn on_instance_message(&mut self, message: crate::instance::Message) {
        eprintln!("ADA: instance {}", message.as_str());
        match message {
            crate::instance::Message::Open => {
                self.apply_window_actions(message.window_actions())
            }
            crate::instance::Message::Quit => self.quit_now(),
        }
    }

    /// Posts the entry's host event (`ada.tray.action`) to the views, if it has one.
    fn send_tray_event(&self, action: TrayAction) {
        let (Some(host), Some((name, data))) = (&self.nsh, action.event()) else {
            return;
        };
        host.send(name, data);
    }
}

/// The tray entry's name for the log (`tray.open`, …), never a translated label.
fn tray_name(action: TrayAction) -> &'static str {
    action.label_key()
}

/// The start-up line about the decorations: which bar the person sees.
fn chrome_report(
    chrome: crate::window::Chrome,
    window: &crate::platform::host::Window,
) -> String {
    let frame = match crate::platform::desktop::window_frame_extents(window) {
        Some([left, right, top, bottom]) => {
            format!("the window manager reports a frame of {left}, {right}, {top}, {bottom} px")
        }
        None => "the window manager reports no frame".to_owned(),
    };
    format!("{} ({frame})", chrome.as_str())
}
