//! Per-OS host backend: window lifecycle, NSH view mounting and the application loop.
//!
//! Only `linux.rs` may reference GTK4; `macos.rs` and `windows.rs` build on
//! `nsh-platform-macos` and `nsh-platform-windows`. Shared shell logic in `ui.rs` talks to
//! this module through [`Window`] and [`Pump`], never to a toolkit directly.

use std::time::Instant;

use futures_channel::mpsc::UnboundedReceiver;

/// What the platform runner needs after the shared startup has loaded the data directory.
pub(crate) struct Startup {
    pub data: crate::data::AppData,
    pub instance: Option<crate::instance::Channel>,
    pub look: crate::theme::Look,
    pub settings: serde_json::Value,
    pub started: Instant,
}

/// The asynchronous event sources the shell drains on its own loop. On Linux they are moved
/// into the GLib main context; on macOS/Windows the shell thread polls them.
pub(crate) struct Pump {
    pub tray: UnboundedReceiver<crate::tray::Action>,
    pub instance: Option<UnboundedReceiver<crate::instance::Message>>,
    pub events: Option<UnboundedReceiver<crate::nsh::Event>>,
}

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::*;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub(crate) use windows::*;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub(crate) use linux::*;

/// The NSH backend crate selected for this target.
#[cfg(target_os = "linux")]
pub mod nsh {
    pub use nsh_platform_linux::*;
}

#[cfg(target_os = "macos")]
pub mod nsh {
    pub use nsh_platform_macos::*;
}

#[cfg(target_os = "windows")]
pub mod nsh {
    pub use nsh_platform_windows::*;
}

/// The window handle the shared shell sees on macOS/Windows.
///
/// NSH's standalone runner (`run_app`) owns the native window. On macOS it keeps the system frame
/// (the views hide the system title bar with NSH's `titleBar` style and keep the native traffic
/// lights); on Windows this host declares client-side chrome (`is_decorated() == false`,
/// `undecorate() -> Ok(())`, `has_frame() -> Some(false)`) and the views request the frameless
/// window with `currentWindow().set({ frame: "none" })` through the NSH desktop API
/// (`nsh-platform-windows` 0.9.0). Hide/show/focus delegate to the views through the NSH host
/// channel (`ada.window.action`, see [`crate::window::ACTION`]); when no views are mounted yet
/// they are a documented no-op and never report an error to the user. On Windows the views'
/// native `windowControl`/`windowDrag` execute minimize/maximize/close/drag; on macOS the system
/// traffic lights and the views' native `desktop` props do. Live appearance/asset-root updates
/// still need an `AppView` handle that `run_app` does not expose; they degrade with an explicit
/// message and restarting ADA applies the new settings. See `nsh.rs` for the same limitation.
#[cfg(not(target_os = "linux"))]
pub struct Window {
    /// The NSH host channel once the views are mounted; `None` before they start or after they
    /// fail. `macos.rs`/`windows.rs` send `ada.window.action` through it.
    events: std::cell::RefCell<Option<nsh_engine::HostChannel>>,
}

#[cfg(not(target_os = "linux"))]
impl Window {
    pub(crate) fn new() -> Self {
        Self {
            events: std::cell::RefCell::new(None),
        }
    }

    /// Records the NSH host channel the views listen on (`None` when they are not mounted).
    pub(crate) fn set_event_sink(&self, channel: Option<nsh_engine::HostChannel>) {
        *self.events.borrow_mut() = channel;
    }

    /// Emits one window lifecycle action to the views as `ada.window.action`. Without mounted
    /// views the action has nobody to execute it: a documented no-op, never an error.
    pub(crate) fn delegate(&self, action: crate::window::Action) {
        let Some(channel) = self.events.borrow().as_ref().cloned() else {
            return;
        };
        let (name, data) = action.event();
        if let Err(error) = channel.send(name, data) {
            eprintln!(
                "ADA: window action {} not delivered to the views: {error}",
                action.as_str()
            );
        }
    }

    pub(crate) fn mount(&self, _host: Option<&crate::nsh::NshHost>, failure: Option<&str>) {
        if let Some(reason) = failure {
            eprintln!("ADA: NSH views unavailable ({reason})");
        }
    }

    pub(crate) fn clear_views(&self) {}

    pub(crate) fn show_failure(&self, reason: &str) {
        eprintln!("ADA: NSH views unavailable ({reason})");
    }

    pub(crate) fn width(&self) -> i32 {
        0
    }

    pub(crate) fn is_active(&self) -> bool {
        false
    }

    /// macOS keeps the system frame and draws the views' own bar below it with the native traffic
    /// lights; Windows overrides this in `windows.rs` to declare client-drawn chrome.
    #[cfg(target_os = "macos")]
    pub(crate) fn is_decorated(&self) -> bool {
        true
    }

    /// macOS keeps the system frame; Windows overrides this in `windows.rs` and leaves the
    /// frameless request to the views' NSH `frame: "none"`.
    #[cfg(target_os = "macos")]
    pub(crate) fn undecorate(&self) -> Result<(), String> {
        Err("undecorate_window is not supported by the NSH standalone runner; the system window frame is kept".into())
    }

    /// macOS keeps the system frame; Windows overrides this in `windows.rs` with `Some(false)`.
    #[cfg(target_os = "macos")]
    pub(crate) fn has_frame(&self) -> Option<bool> {
        Some(true)
    }

    /// macOS reports no server frame extents; Windows overrides this in `windows.rs` too.
    #[cfg(target_os = "macos")]
    pub(crate) fn frame_extents(&self) -> Option<[u32; 4]> {
        None
    }

    pub(crate) fn present(&self) {}

    pub(crate) fn quit(&self) {
        quit_runner();
    }

    /// macOS keeps the system title bar and its buttons; Windows overrides this in `windows.rs`
    /// because the views' native NSH `windowControl`/`windowDrag` carry out those gestures with
    /// the frameless window.
    #[cfg(target_os = "macos")]
    pub(crate) fn run_command(&self, command: crate::window::Command) -> Result<(), String> {
        Err(format!(
            "window command {} is not supported with the NSH standalone runner; the system title bar handles it",
            command.name()
        ))
    }
}

/// No toolkit signal wiring to attach on macOS/Windows: the shell pump is driven by the shell
/// thread in [`run_with_nsh`].
#[cfg(not(target_os = "linux"))]
pub(crate) fn attach(_shell: &std::rc::Rc<std::cell::RefCell<crate::ui::Shell>>) {}

/// Starts the shared shell on its own thread and runs NSH's standalone runner on the main thread.
///
/// The shell owns the data/store and talks to the views through the NSH host channel; it never
/// touches NSH widgets from outside the engine. `run_app` creates the AppView, loads the bundle
/// and owns the native window loop.
#[cfg(not(target_os = "linux"))]
pub(crate) fn run_with_nsh(
    startup: Startup,
    mut options: nsh::AppOptions,
    run_app: fn(nsh::AppSource, nsh::AppOptions) -> std::process::ExitCode,
) {
    let (tx, rx) = std::sync::mpsc::channel::<Result<nsh_engine::HostChannel, String>>();
    let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
    let handle = std::thread::Builder::new()
        .name("ada-shell".into())
        .spawn(move || {
            let shell = crate::ui::Shell::new(startup.data, startup.instance, Window::new());
            let channel = shell
                .borrow()
                .host_channel()
                .ok_or_else(|| "the NSH host could not be created".to_owned());
            let started = channel.is_ok();
            let _ = tx.send(channel);
            if started {
                pump_loop(shell, &stop_rx);
            }
        })
        .ok();
    match rx.recv() {
        Ok(Ok(channel)) => {
            options.host = channel;
            match crate::nsh::embedded_bundle() {
                Ok(bundle) => {
                    let _exit = run_app(nsh::AppSource::Bundle(bundle), options);
                }
                Err(error) => eprintln!("ADA: NSH bundle unavailable: {error}"),
            }
        }
        Ok(Err(error)) => eprintln!("ADA: shell start failed: {error}"),
        Err(error) => eprintln!("ADA: shell start failed: {error}"),
    }
    let _ = stop_tx.send(());
    if let Some(handle) = handle {
        let _ = handle.join();
    }
    crate::engine_lifecycle::shared().finish_close();
    crate::debug::stop();
}

/// Runs the shell loop on macOS/Windows against the NSH standalone runner. Linux has its
/// own GLib loop inside `linux.rs`.
///
/// The standalone NSH runners expose no way to attach a foreign host event source to their
/// native loop, so the pump receivers are forwarded to one std channel by three tiny helper
/// threads (they block on the futures channels). The shell thread then blocks on that channel
/// (waking immediately for tray, instance and NSH events) and only checks the stop signal and
/// the ready timeout every 100 ms, instead of polling every 10 ms.
#[cfg(not(target_os = "linux"))]
pub(crate) fn pump_loop(
    shell: std::rc::Rc<std::cell::RefCell<crate::ui::Shell>>,
    stop: &std::sync::mpsc::Receiver<()>,
) {
    enum Wake {
        Tray(crate::tray::Action),
        Instance(crate::instance::Message),
        Event(crate::nsh::Event),
    }

    let (wake_tx, wake_rx) = std::sync::mpsc::channel::<Wake>();
    if let Some(pump) = shell.borrow_mut().take_pump() {
        let tx = wake_tx.clone();
        let _ = std::thread::Builder::new()
            .name("ada-pump-tray".into())
            .spawn(move || {
                use futures_util::StreamExt;
                let mut tray = pump.tray;
                futures_executor::block_on(async move {
                    while let Some(action) = tray.next().await {
                        if tx.send(Wake::Tray(action)).is_err() {
                            break;
                        }
                    }
                });
            });
        if let Some(mut instance) = pump.instance {
            let tx = wake_tx.clone();
            let _ = std::thread::Builder::new()
                .name("ada-pump-instance".into())
                .spawn(move || {
                    use futures_util::StreamExt;
                    futures_executor::block_on(async move {
                        while let Some(message) = instance.next().await {
                            if tx.send(Wake::Instance(message)).is_err() {
                                break;
                            }
                        }
                    });
                });
        }
        if let Some(mut events) = pump.events {
            let tx = wake_tx.clone();
            let _ = std::thread::Builder::new()
                .name("ada-pump-events".into())
                .spawn(move || {
                    use futures_util::StreamExt;
                    futures_executor::block_on(async move {
                        while let Some(event) = events.next().await {
                            if tx.send(Wake::Event(event)).is_err() {
                                break;
                            }
                        }
                    });
                });
        }
    }
    drop(wake_tx);

    let mut closed = false;
    while !closed {
        match stop.try_recv() {
            Ok(()) | Err(std::sync::mpsc::TryRecvError::Disconnected) => break,
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
        match wake_rx.recv_timeout(std::time::Duration::from_millis(100)) {
            Ok(wake) => {
                if let Ok(mut guard) = shell.try_borrow_mut() {
                    match wake {
                        Wake::Tray(action) => guard.on_tray_action(action),
                        Wake::Instance(message) => guard.on_instance_message(message),
                        Wake::Event(event) => guard.on_nsh_event(event),
                    }
                    guard.check_ready_timeout();
                    closed = guard.is_closed();
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if let Ok(mut guard) = shell.try_borrow_mut() {
                    guard.check_ready_timeout();
                    closed = guard.is_closed();
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                if let Ok(mut guard) = shell.try_borrow_mut() {
                    guard.check_ready_timeout();
                    closed = guard.is_closed();
                }
                if !closed {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
            }
        }
    }
    if let Ok(mut guard) = shell.try_borrow_mut() {
        guard.cleanup();
    }
}

