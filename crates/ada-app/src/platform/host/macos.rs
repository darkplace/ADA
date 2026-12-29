#![cfg(target_os = "macos")]
//! macOS host: `nsh-platform-macos` (AppKit) standalone runner.
//!
//! `run_app` owns the NSApp/AppView and its system-frame window, so the shell keeps the server
//! title-bar chrome (no custom undecorate). Hide/show/focus are delegated to the views as the
//! `ada.window.action` host event (`currentWindow().hide()/show()/focus()`), and are a documented
//! no-op without mounted views: they never return an error to the user. `quit_app` is the
//! supported shutdown path; live theme, locale and asset-root refresh require restarting ADA
//! because `run_app` exposes no `AppView` handle.

use crate::platform::host::nsh;

/// Quits the NSH standalone runner (`run_app` returns on its main thread).
pub(crate) fn quit_runner() {
    nsh::quit_app();
}

/// The macOS AppKit window belongs to `run_app`: every lifecycle action travels to the views as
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
}

/// Runs the shared shell behind `nsh-platform-macos::run_app`.
pub(crate) fn run(startup: super::Startup) {
    let look = startup.look.clone();
    let dirs = crate::nsh::asset_dirs(&startup.data.data_dir, &startup.data.projects);
    let options = crate::nsh::app_options(&look, Some(nsh::AssetBase::Directories(dirs)));
    super::run_with_nsh(startup, options, nsh::run_app);
}
