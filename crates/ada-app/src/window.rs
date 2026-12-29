//! The window commands the views' title bar posts. On Linux the window is frameless
//! (`set_decorated(false)` on GTK 4) and on Windows the host declares client-side chrome while
//! the views request `frame: "none"` through the NSH desktop API, so the views draw the controls
//! and the platform window carries them out (the GTK 4 `ApplicationWindow` on Linux; NSH's
//! native `windowControl`/`windowDrag` on Windows).
//!
//! * `ada.window.minimize`, `ada.window.toggle_maximize` and `ada.window.close` act on the window
//!   once; `ada.window.drag` starts a window move and is posted when the pointer goes down on the
//!   bar outside its buttons.
//! * A post that is not one of these four is not registered and the host rejects it.
//! * The commands carry no data and never reload the snapshot; they get no reply.
//!
//! The opposite direction is [`CHROME`]: the shell tells the views whether the window is
//! client-decorated or server-decorated (`{ "decorations": "client" | "server" }`), so a
//! compositor that keeps its own bar does not end up with two title bars. The Windows host
//! reports `client` because its views draw the bar over the frameless NSH window.
//!
//! And [`ACTION`]: on macOS/Windows the NSH standalone runner owns the native window, so the shell
//! cannot hide, show or focus it directly; it emits `ada.window.action` (`{ "action": "hide" |
//! "show" | "focus" }`) and the views run `currentWindow().hide()/show()/focus()`. Linux keeps
//! applying those actions through GTK 4 (see `platform/host/linux.rs`).
//!
//! The first bounds are here too: `startMaximized` (General → Window) decides between opening
//! maximized and windowed, with the same restore size either way, as the legacy maximizes after
//! the first show (`index.ts:203`). The size and the minimum are the legacy `BrowserWindow` ones
//! (`src/main/index.ts:169-177`: `width: 1400, height: 900, minWidth: 960, minHeight: 600`).
use serde_json::{Value, json};

pub const MINIMIZE: &str = "ada.window.minimize";
pub const TOGGLE_MAXIMIZE: &str = "ada.window.toggle_maximize";
pub const CLOSE: &str = "ada.window.close";
pub const DRAG: &str = "ada.window.drag";

/// Host event: which decorations the window got, `{ "decorations": "client" | "server" }`.
///
/// * `client`: the window is frameless and the views draw their own title bar (with the four posts
///   above), as the legacy `frame: false` window did. Linux grants this through client-side
///   decorations and Windows declares it while the views request the NSH `frame: "none"` window.
/// * `server`: the environment kept its own bar; the views hide theirs so the two never stack.
///
/// The value is fixed while the window lives (GPUI has no call to change decorations after
/// creation), so it is sent once, when the views report `ada.state`, and again after a restart of
/// the views. A view that binds it must register the listener before it mounts (module load, the
/// same place `connectLayout` runs).
pub const CHROME: &str = "ada.window.chrome";

/// Host event: a window lifecycle action the views carry out on macOS/Windows (`{ "action":
/// "hide" | "show" | "focus" }`). The NSH standalone runner owns the native window there, so the
/// shell delegates hide/show/focus to the views instead of returning an unsupported error; with
/// no views mounted the action is a documented no-op.
pub const ACTION: &str = "ada.window.action";

/// Every post of this module, in the order the views list them.
pub const COMMANDS: [&str; 4] = [MINIMIZE, TOGGLE_MAXIMIZE, CLOSE, DRAG];

/// The size the legacy window opens at, and the size it returns to when unmaximized
/// (`src/main/index.ts:170-171`).
pub const WIDTH: f32 = 1400.;
pub const HEIGHT: f32 = 900.;

/// The smallest the window may be dragged (`src/main/index.ts:172-173`).
pub const MIN_WIDTH: f32 = 960.;
pub const MIN_HEIGHT: f32 = 600.;

/// Whether closing the window leaves the app running in the system tray: `closeToTray` is on, the
/// app is not quitting (legacy `index.ts`: `if (quitting || !getSettings().closeToTray) return`,
/// otherwise the close is prevented and the window hidden) and a panel really shows the tray item.
/// Both close paths ask this one function: the platform's close button, through
/// `Window::on_window_should_close`, and the views' title-bar close, through [`Command::Close`].
///
/// `tray_registered` is the safety net the legacy never needed: an icon that was never registered
/// (no session bus, no panel) cannot bring the window back, so a close ends the app instead of
/// leaving it hidden with no way to return. The app quits the ordinary way, releasing its locks.
pub fn closes_to_tray(close_to_tray: bool, quitting: bool, tray_registered: bool) -> bool {
    close_to_tray && !quitting && tray_registered
}

/// The window lifecycle actions the shell applies: GTK 4 on Linux, and on macOS/Windows the
/// [`ACTION`] event to the views.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Hide,
    Show,
    Focus,
}

impl Action {
    /// The word in the payload.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hide => "hide",
            Self::Show => "show",
            Self::Focus => "focus",
        }
    }

    /// The English past participle for the log when a platform refuses the action.
    pub fn past_participle(self) -> &'static str {
        match self {
            Self::Hide => "hidden",
            Self::Show => "shown",
            Self::Focus => "focused",
        }
    }

    /// The [`ACTION`] payload.
    pub fn payload(self) -> Value {
        json!({ "action": self.as_str() })
    }

    /// The host event name and payload (`ada.window.action`).
    pub fn event(self) -> (&'static str, Value) {
        (ACTION, self.payload())
    }

    /// Bringing the window back from the tray or a second launch: show and then focus, the same
    /// outcome GTK's `show()` + `present()` gives on Linux.
    pub const RESTORE: &'static [Self] = &[Self::Show, Self::Focus];
}

/// What the environment granted for the decorations the app asked for (`set_decorated(false)`):
/// the line the shell prints at start-up, so a window that kept the system's bar says so.
pub fn decorations_report(decorated: bool) -> &'static str {
    match Chrome::of(decorated) {
        Chrome::Client => "client-side decorations granted: the views draw the title bar",
        Chrome::Server => "client-side decorations not granted: the system keeps its title bar",
    }
}

/// Which decorations the window has once GTK / the window manager has answered.
pub fn chrome(decorated: bool, framed: Option<bool>) -> Chrome {
    match framed {
        Some(true) => Chrome::Server,
        Some(false) => Chrome::Client,
        None => Chrome::of(decorated),
    }
}

/// Which decorations the window really has, as [`CHROME`] tells the views.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chrome {
    /// The window is frameless; the views draw the title bar.
    Client,
    /// The compositor draws the bar; the views hide theirs.
    Server,
}

impl Chrome {
    /// The decorations the platform reports (`is_decorated() == true` means server frame;
    /// Windows declares `false` because its views draw the title bar over the frameless window).
    pub fn of(decorated: bool) -> Self {
        if decorated { Self::Server } else { Self::Client }
    }

    /// The word in the payload.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Client => "client",
            Self::Server => "server",
        }
    }

    /// The [`CHROME`] payload.
    pub fn payload(self) -> Value {
        json!({ "decorations": self.as_str() })
    }
}

/// The window title: always just `ADA`. The views draw the bar, so it shows where the system
/// lists the window (task bar and window switcher) without localized prose.
pub fn title(_language: &str) -> &'static str {
    "ADA"
}

/// The legacy app icon (`resources/icon.png`, byte for byte the file the package ships), decoded
/// once and resized to the 128 px the window property carries. It becomes `_NET_WM_ICON`, so a
/// task bar or window switcher that does not read the desktop entry still shows ADA instead of the
/// generic X11 window glyph. A broken embedded PNG only leaves the property alone.
///
/// 128 is the largest square that fits one X `ChangeProperty` request: a 256 × 256 icon is
/// 65 538 CARDINALs, past the protocol's 65 529-unit limit, and the server rejects it (the property
/// is then absent, which is how a 256 px icon silently did nothing). The themed icon installed by
/// `ada-install.sh` carries the full 1024 px artwork for launchers.
pub fn icon() -> Option<std::sync::Arc<image::RgbaImage>> {
    // The same file `ada-package.sh` compares against `resources/icon.png`.
    let bytes = include_bytes!("../../../views/assets/identity/app-icon.png");
    let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Png).ok()?;
    let icon = image
        .resize(128, 128, image::imageops::FilterType::Lanczos3)
        .to_rgba8();
    Some(std::sync::Arc::new(icon))
}

/// The size the window opens at, and the size it returns to when unmaximized (`1400 × 900`).
pub fn default_size() -> (i32, i32) {
    (WIDTH as i32, HEIGHT as i32)
}

/// The smallest size the window accepts (`960 × 600`).
pub fn min_size() -> (i32, i32) {
    (MIN_WIDTH as i32, MIN_HEIGHT as i32)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Minimize,
    ToggleMaximize,
    Close,
    Drag,
}

impl Command {
    /// The command a post name stands for; `None` for any other name.
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            MINIMIZE => Some(Self::Minimize),
            TOGGLE_MAXIMIZE => Some(Self::ToggleMaximize),
            CLOSE => Some(Self::Close),
            DRAG => Some(Self::Drag),
            _ => None,
        }
    }

    /// The post name of this command (the inverse of [`Command::parse`]).
    pub fn name(self) -> &'static str {
        match self {
            Self::Minimize => MINIMIZE,
            Self::ToggleMaximize => TOGGLE_MAXIMIZE,
            Self::Close => CLOSE,
            Self::Drag => DRAG,
        }
    }

    /// Carries the command out on the platform window.
    pub fn run(self, window: &crate::platform::host::Window) -> Result<(), String> {
        window.run_command(self)
    }
}

