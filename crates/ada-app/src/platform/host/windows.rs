#![cfg(target_os = "windows")]
//! Windows host: `nsh-platform-windows` (Win32/Direct2D) standalone runner.
//!
//! `run_app` owns the top-level window. This host declares client-side chrome (`is_decorated()
//! == false`, `undecorate() -> Ok(())`, `has_frame() -> Some(false)`), so `ada.window.chrome`
//! reports `{ "decorations": "client" }` and the views draw their own title bar. The actual
//! frameless switch is requested by the views with `currentWindow().set({ frame: "none" })` from
//! the NSH desktop API (`nsh-platform-windows` 0.9.0), which also carries out the native
//! minimize/maximize/close/drag gestures through `windowControl` and `windowDrag`; no Win32
//! subclassing lives in `ada-app`. Hide/show/focus are delegated to the views as the
//! `ada.window.action` host event (`currentWindow().hide()/show()/focus()`), and are a documented
//! no-op without mounted views: they never return an error to the user. `run_app` returns no
//! close handle from another thread, so quit cleans up the shell and ends the process; live
//! theme, locale and asset-root refresh require restarting ADA because the standalone runner
//! exposes no `AppView` handle.

use crate::platform::host::nsh;

/// Ends the process after the shell has released its locks and background workers.
///
/// `nsh-platform-windows::run_app` exposes no way to close its top-level window from another
/// thread; once `Shell::quit_now` has cleaned up, exiting here is the supported shutdown path.
pub(crate) fn quit_runner() {
    eprintln!("ADA: quitting");
    std::process::exit(0);
}

/// The Win32 window belongs to `run_app`: every lifecycle action travels to the views as
/// `ada.window.action` (see `Window::delegate` in `platform/host/mod.rs`). Without mounted views
/// it is a documented no-op and never an error.
impl super::Window {
    pub(crate) fn hide(&self) -> Result<(), String> {
        self.delegate(crate::window::Action::Hide);
        Ok(())
    }

    pub(crate) fn show(&self) -> Result<(), String> {
        self.delegate(crate::window::Action::Show);
        Ok(())
    }

    pub(crate) fn focus(&self) -> Result<(), String> {
        self.delegate(crate::window::Action::Focus);
        Ok(())
    }

    pub(crate) fn apply(&self, action: crate::window::Action) -> Result<(), String> {
        match action {
            crate::window::Action::Hide => self.hide(),
            crate::window::Action::Show => self.show(),
            crate::window::Action::Focus => self.focus(),
        }
    }

    /// The Windows host declares client-drawn chrome: the views draw the title bar and request
    /// the frameless NSH window, so there is no server frame to keep.
    pub(crate) fn is_decorated(&self) -> bool {
        false
    }

    /// Declares client-side chrome to the shared shell. The real frameless request is executed
    /// by the views with `currentWindow().set({ frame: "none" })` through the NSH desktop API
    /// (`nsh-platform-windows` 0.9.0); `AppOptions` exposes no per-window frame field.
    pub(crate) fn undecorate(&self) -> Result<(), String> {
        Ok(())
    }

    /// No native server frame is reported: the NSH frameless window gives the client area the
    /// whole window, with hit-testing for `windowDrag`, `windowControl` and `windowResize`.
    pub(crate) fn has_frame(&self) -> Option<bool> {
        Some(false)
    }

    /// No server frame extents: the window is frameless and the views own the top chrome.
    pub(crate) fn frame_extents(&self) -> Option<[u32; 4]> {
        None
    }

    /// Window posts (`ada.window.*`) have no native handle here: with the frameless window the
    /// NSH `windowControl`/`windowDrag` views execute minimize, maximize, close and drag natively.
    pub(crate) fn run_command(&self, command: crate::window::Command) -> Result<(), String> {
        Err(format!(
            "window command {} is not supported with the NSH standalone runner; the views' native window controls handle it",
            command.name()
        ))
    }
}

/// Runs the shared shell behind `nsh-platform-windows::run_app`.
pub(crate) fn run(startup: super::Startup) {
    let look = startup.look.clone();
    let dirs = crate::nsh::asset_dirs(&startup.data.data_dir, &startup.data.projects);
    let options = crate::nsh::app_options(&look, Some(nsh::AssetBase::Directories(dirs)));
    super::run_with_nsh(startup, options, nsh::run_app);
}
