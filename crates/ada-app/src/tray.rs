//! The system tray, ported from the legacy `ensureTray` (`src/main/index.ts` 226-270).
//!
//! * The item is an `org.kde.StatusNotifierItem` on the session bus, at `/StatusNotifierItem`, and
//!   its menu is a `com.canonical.dbusmenu` object at `/MenuBar`. The bus name is
//!   `org.kde.StatusNotifierItem-<pid>-1`, the one a panel's `org.kde.StatusNotifierWatcher`
//!   expects; the item is registered again whenever a watcher appears (a panel that starts after
//!   the app, or restarts). Without a session bus or without a watcher the app still runs and only
//!   the log says so.
//! * The menu is the legacy one, with the legacy texts: `tray.open`, `tray.newProject`,
//!   `tray.settings`, a separator and `tray.quit`, in that order. The labels come from the saved
//!   interface language (`tray.*` in the legacy locales, all fourteen), never from a translation of
//!   this file: `TRAY_STRINGS` holds the legacy labels verbatim; the tooltip is always `ADA` (no
//!   localized prose) for the tray title.
//! * The icon is the legacy `resources/tray.png` (22×22) and `resources/tray@2x.png` (44×44),
//!   embedded byte for byte and decoded here into the ARGB32 pixmaps the spec carries (network byte
//!   order, unpremultiplied), so no icon theme is needed. `IconName` stays empty.
//! * The tray runs on its own thread (zbus' blocking connection, which owns its executor) and never
//!   touches the GPUI window. Every entry sends an [`Action`] down an unbounded channel that the
//!   shell drains on the main thread; [`Action::event`] says which host event carries it to the
//!   views (`ada.tray.action`, the port of the legacy `tray:action`).
//! * Lifecycle: [`Tray::stop`] signals the thread and joins it, so no thread outlives the app and
//!   the bus name is released before the process exits. Dropping the handle without `stop` only
//!   signals.
//!
//! ## What a panel reads (and why the shape matters)
//!
//! The host side is KDE's `StatusNotifierItemSource` and its `DBusMenuImporter`, which is what
//! Plasma runs for an item in the system tray. On a right click Plasma calls `updateMenu`, which
//! calls `AboutToShow(0)` and then `GetLayout(0, 1, [])`, decodes the reply as
//! `QDBusPendingReply<uint, DBusMenuLayoutItem>` and turns every child into a `QAction`. Three
//! consequences the port has to honour:
//!
//! * `GetLayout` answers **one struct** `(ia{sv}av)` whose `av` children are variants of the same
//!   struct ([`Layout`]). The flat `a(ia{sv}av)` this file used to answer with only decoded in this
//!   file's own host doubles; Qt refuses it (`QDBusPendingReply` is invalid) and the panel pops an
//!   empty menu, i.e. nothing at all.
//! * `Menu` must be a real object path exported on the same connection as the item (it is,
//!   [`MENU_PATH`]), and `AboutToShow` must answer: `false` means "the layout you have is current",
//!   and Plasma still refreshes when the menu it built is empty.
//! * `ContextMenu` is the fallback for hosts that cannot read a dbusmenu. Plasma only calls it when
//!   it found no usable `Menu`, so it does not repeat the entry list: the menu lives once, in
//!   [`Menu`]. `ItemIsMenu` stays `false` because a primary click opens the window, the legacy
//!   `tray.on("click")`; `true` would make the panel open the menu on a left click instead.
//!
//! ## closeToTray
//!
//! The legacy hides the window on close while `Settings → General → closeToTray` is on and quits
//! otherwise. The port vetoes the close (`Window::on_window_should_close`) and hides the window
//! itself, because GPUI 0.3.12 has no window hide on X11: [`crate::x11::hide`] unmaps the X window
//! and puts it off the task bar, so the app, its tasks and the specialist keep running while the
//! window leaves the desktop. The tray's Open — and `ada --open` — map it back and activate it
//! ([`crate::x11::show`]). The decision lives in [`crate::window::closes_to_tray`] and is shared by
//! the system close button and the views' title-bar close, so both take the same path, as the
//! legacy's single `win.on("close")` did.
//!
//! The setting starts **off** in this port ([`crate::settings::defaults`]), not on as in the legacy
//! `DEFAULT_SETTINGS`: a close must end the app until the panel menu is verified on the user's
//! desktop. The switch in Settings → General turns the legacy behaviour on.
//!
//! Hiding is only safe while an icon is really there to bring the window back. A watcher can be
//! absent (no panel, a bus without `org.kde.StatusNotifierWatcher`, a tray thread that never
//! started), and then a hidden window is a lost app: the legacy never had this state because
//! Electron's `Tray` constructor either produced a tray or threw. [`Tray::registered`] carries the
//! answer to the close paths, which hide only while it is set; otherwise they close the window and
//! the app quits, releasing the project locks on the way out.
//!
//! ## Control (the launcher's actions)
//!
//! [`crate::instance`] is the channel `--open`, `--quit` and a second launch use: a socket in the
//! data directory that needs no bus and no tray. This connection still owns `dev.ada.views`
//! and serves the same two actions at `/Control`, for a launcher that calls them over the bus on a
//! desktop where one exists; it posts the same [`Action`]s the menu posts, so both take one path.
//! It is best effort: without a session bus, or with a name another instance already owns, the app
//! runs exactly as before and the socket still answers.
#[cfg(target_os = "linux")]
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_os = "linux")]
use std::sync::mpsc::Receiver;
use std::sync::Arc;
#[cfg(target_os = "linux")]
use std::time::Duration;

use futures_channel::mpsc::UnboundedSender;
use serde_json::{Value as Json, json};
#[cfg(target_os = "linux")]
use zbus::zvariant::{ObjectPath, OwnedValue, Value};

pub const ITEM_PATH: &str = "/StatusNotifierItem";
pub const MENU_PATH: &str = "/MenuBar";
pub const ITEM_INTERFACE: &str = "org.kde.StatusNotifierItem";
pub const MENU_INTERFACE: &str = "com.canonical.dbusmenu";
pub const WATCHER: &str = "org.kde.StatusNotifierWatcher";
pub const WATCHER_PATH: &str = "/StatusNotifierWatcher";
pub const BUS_PREFIX: &str = "org.kde.StatusNotifierItem";

/// The control object the launcher's actions call: the app id the package and the window declare,
/// so `--quit` reaches the instance already running.
pub const CONTROL_NAME: &str = "dev.ada.views";
pub const CONTROL_PATH: &str = "/Control";
pub const CONTROL_INTERFACE: &str = "dev.ada.Control";

/// The host event that carries a tray entry to the views: the port of the legacy `tray:action`
/// IPC (preload `onTrayAction`), whose payload names the legacy action (`new` or `settings`).
pub const ACTION_EVENT: &str = "ada.tray.action";

/// The legacy tray icon, byte for byte (`resources/tray.png` / `resources/tray@2x.png` in the
/// legacy tree; the same files live at the repository root).
const TRAY_PNG: &[u8] = include_bytes!("../assets/tray.png");
const TRAY_PNG_2X: &[u8] = include_bytes!("../assets/tray@2x.png");

/// The legacy tray title, and the SNI `Id` a host groups the item under.
const ID: &str = "ada";
const TITLE: &str = "ADA";

// --- the menu model -------------------------------------------------------------------------

/// The four legacy entries, in the legacy order. The separator is not an action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Open,
    NewProject,
    Settings,
    Quit,
}

/// The dbusmenu ids: the root is 0 and the legacy order is the number order.
pub const SEPARATOR_ID: i32 = 4;
pub const MENU_IDS: [i32; 5] = [
    Action::Open.menu_id(),
    Action::NewProject.menu_id(),
    Action::Settings.menu_id(),
    SEPARATOR_ID,
    Action::Quit.menu_id(),
];

impl Action {
    /// The dbusmenu id of this entry (`4` is the separator, so `Quit` is `5`).
    pub const fn menu_id(self) -> i32 {
        match self {
            Self::Open => 1,
            Self::NewProject => 2,
            Self::Settings => 3,
            Self::Quit => 5,
        }
    }

    /// The action a chosen menu id stands for; `None` for the root, the separator and unknown ids.
    pub fn from_menu_id(id: i32) -> Option<Self> {
        match id {
            1 => Some(Self::Open),
            2 => Some(Self::NewProject),
            3 => Some(Self::Settings),
            5 => Some(Self::Quit),
            _ => None,
        }
    }

    /// The legacy key whose text is the label (`tray.open`, …).
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Open => "tray.open",
            Self::NewProject => "tray.newProject",
            Self::Settings => "tray.settings",
            Self::Quit => "tray.quit",
        }
    }

    /// The host event a tray entry posts to the views, exactly as the legacy sent `tray:action`
    /// with `new` / `settings`. `Open` shows the window and `Quit` ends the app: neither tells the
    /// views anything here.
    pub fn event(self) -> Option<(&'static str, Json)> {
        match self {
            Self::NewProject => Some((ACTION_EVENT, json!({ "action": "new" }))),
            Self::Settings => Some((ACTION_EVENT, json!({ "action": "settings" }))),
            Self::Open | Self::Quit => None,
        }
    }

    /// The window lifecycle actions the entry asks for: on macOS/Windows they travel to the views
    /// as `ada.window.action` (`show` then `focus` for Open, New project and Settings; Quit ends
    /// the app instead of touching the window). Linux applies the same list through GTK 4.
    pub fn window_actions(self) -> &'static [crate::window::Action] {
        match self {
            Self::Open | Self::NewProject | Self::Settings => crate::window::Action::RESTORE,
            Self::Quit => &[],
        }
    }
}

/// The menu/tooltip texts: the menu labels come from the legacy locale files
/// (`src/shared/locales/<lang>.ts`); the tooltip is always `ADA` without prose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Strings {
    pub open: &'static str,
    pub new_project: &'static str,
    pub settings: &'static str,
    pub quit: &'static str,
    pub tooltip: &'static str,
}

impl Strings {
    /// The label of one entry.
    pub fn label(&self, action: Action) -> &'static str {
        match action {
            Action::Open => self.open,
            Action::NewProject => self.new_project,
            Action::Settings => self.settings,
            Action::Quit => self.quit,
        }
    }
}

/// Every language the project ships, with the legacy tray labels verbatim and the tooltip `ADA`.
/// `system` never reaches here: [`crate::nsh::start_locale`] resolves it to a language code first.
pub const TRAY_STRINGS: [(&str, Strings); 14] = [
    (
        "en",
        Strings {
            open: "Open ADA",
            new_project: "New project",
            settings: "Settings",
            quit: "Quit ADA",
            tooltip: "ADA",
        },
    ),
    (
        "es",
        Strings {
            open: "Abrir ADA",
            new_project: "Nuevo proyecto",
            settings: "Ajustes",
            quit: "Salir de ADA",
            tooltip: "ADA",
        },
    ),
    (
        "ca",
        Strings {
            open: "Obre ADA",
            new_project: "Projecte nou",
            settings: "Configuració",
            quit: "Surt d'ADA",
            tooltip: "ADA",
        },
    ),
    (
        "fr",
        Strings {
            open: "Ouvrir ADA",
            new_project: "Nouveau projet",
            settings: "Paramètres",
            quit: "Quitter ADA",
            tooltip: "ADA",
        },
    ),
    (
        "pt",
        Strings {
            open: "Abrir o ADA",
            new_project: "Novo projeto",
            settings: "Configurações",
            quit: "Sair do ADA",
            tooltip: "ADA",
        },
    ),
    (
        "de",
        Strings {
            open: "ADA öffnen",
            new_project: "Neues Projekt",
            settings: "Einstellungen",
            quit: "ADA beenden",
            tooltip: "ADA",
        },
    ),
    (
        "it",
        Strings {
            open: "Apri ADA",
            new_project: "Nuovo progetto",
            settings: "Impostazioni",
            quit: "Esci da ADA",
            tooltip: "ADA",
        },
    ),
    (
        "zh",
        Strings {
            open: "打开 ADA",
            new_project: "新建项目",
            settings: "设置",
            quit: "退出 ADA",
            tooltip: "ADA",
        },
    ),
    (
        "ja",
        Strings {
            open: "ADA を開く",
            new_project: "新規プロジェクト",
            settings: "設定",
            quit: "ADA を終了",
            tooltip: "ADA",
        },
    ),
    (
        "ko",
        Strings {
            open: "ADA 열기",
            new_project: "새 프로젝트",
            settings: "설정",
            quit: "ADA 종료",
            tooltip: "ADA",
        },
    ),
    (
        "ar",
        Strings {
            open: "فتح ADA",
            new_project: "مشروع جديد",
            settings: "الإعدادات",
            quit: "الخروج من ADA",
            tooltip: "ADA",
        },
    ),
    (
        "uk",
        Strings {
            open: "Відкрити ADA",
            new_project: "Новий проєкт",
            settings: "Налаштування",
            quit: "Вийти з ADA",
            tooltip: "ADA",
        },
    ),
    (
        "ru",
        Strings {
            open: "Открыть ADA",
            new_project: "Новый проект",
            settings: "Настройки",
            quit: "Выйти из ADA",
            tooltip: "ADA",
        },
    ),
    (
        "hi",
        Strings {
            open: "ADA खोलें",
            new_project: "नया प्रोजेक्ट",
            settings: "सेटिंग्स",
            quit: "ADA बंद करें",
            tooltip: "ADA",
        },
    ),
];

/// The tray texts for an interface language; anything unknown takes English, as the legacy
/// `translate` falls back to `MESSAGES.en`.
pub fn strings(language: &str) -> &'static Strings {
    TRAY_STRINGS
        .iter()
        .find(|(code, _)| *code == language)
        .map(|(_, strings)| strings)
        .unwrap_or(&TRAY_STRINGS[0].1)
}

/// The tray texts for a saved interface language: `system` follows `ADA_LOCALE` and unknown tags
/// fall back to English through [`crate::nsh::start_locale`]. The snapshot uses this so the views
/// render the menu from the same localized labels as the Linux tray.
pub fn strings_for(language: &str) -> &'static Strings {
    strings(&crate::nsh::start_locale(language))
}

/// `Settings → General → closeToTray` from an effective settings document. The default is this
/// port's: `false`, so closing the window closes the app until the panel menu is verified on the
/// user's desktop and the switch in Settings is turned on. The legacy `DEFAULT_SETTINGS` had it on.
pub fn close_to_tray_setting(settings: &Json) -> bool {
    settings
        .get("closeToTray")
        .and_then(Json::as_bool)
        .unwrap_or(false)
}

/// One dbusmenu item: its id, whether it is the separator, and the action it carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub id: i32,
    pub action: Option<Action>,
}

/// The legacy menu, in order: four entries with the separator between Settings and Quit.
pub const MENU: [Entry; 5] = [
    Entry {
        id: MENU_IDS[0],
        action: Some(Action::Open),
    },
    Entry {
        id: MENU_IDS[1],
        action: Some(Action::NewProject),
    },
    Entry {
        id: MENU_IDS[2],
        action: Some(Action::Settings),
    },
    Entry {
        id: SEPARATOR_ID,
        action: None,
    },
    Entry {
        id: MENU_IDS[4],
        action: Some(Action::Quit),
    },
];


/// One `IconPixmap` entry: width, height and ARGB32 pixels.
pub type Pixmap = (i32, i32, Vec<u8>);

/// The `ToolTip` property: icon name, icon pixmaps, title, subtitle.
pub type ToolTip = (String, Vec<Pixmap>, String, String);

/// A dbusmenu layout node: id, properties (`a{sv}`) and children as variants of this same struct
/// (`av`), i.e. the spec's `(ia{sv}av)`.
///
/// It is one struct, never a list: `GetLayout` returns `(u(ia{sv}av))` and every child is a
/// variant that carries the node whole. A flat `a(ia{sv}av)` decodes through a lenient client but
/// not through the one a panel uses (`QDBusPendingReply<uint, DBusMenuLayoutItem>`), which leaves
/// the context menu empty: the icon is there and the right click paints nothing.
#[cfg(target_os = "linux")]
pub type Layout = (i32, HashMap<String, Value<'static>>, Vec<Value<'static>>);

/// dbusmenu wants `_` doubled: a single underscore marks a mnemonic.
#[cfg(target_os = "linux")]
fn label(text: &str) -> String {
    text.replace('_', "__")
}

#[cfg(target_os = "linux")]
fn text(value: &str) -> Value<'static> {
    Value::from(value.to_owned())
}

/// The properties of one entry, filtered by `names` when the caller listed any.
#[cfg(target_os = "linux")]
fn properties(
    entry: &Entry,
    strings: &Strings,
    names: &[String],
) -> HashMap<String, Value<'static>> {
    let mut all: Vec<(&str, Value<'static>)> = Vec::new();
    match entry.action {
        None => all.push(("type", text("separator"))),
        Some(action) => {
            all.push(("label", text(&label(strings.label(action)))));
            all.push(("enabled", Value::from(true)));
            all.push(("visible", Value::from(true)));
        }
    }
    all.into_iter()
        .filter(|(name, _)| names.is_empty() || names.iter().any(|asked| asked == name))
        .map(|(name, value)| (name.to_owned(), value))
        .collect()
}

#[cfg(target_os = "linux")]
fn root_properties(names: &[String]) -> HashMap<String, Value<'static>> {
    [("children-display", text("submenu"))]
        .into_iter()
        .filter(|(name, _)| names.is_empty() || names.iter().any(|asked| asked == name))
        .map(|(name, value)| (name.to_owned(), value))
        .collect()
}

/// One entry as a layout node. The legacy menu is one level deep, so an entry never has children;
/// a submenu would nest here, as a variant of this same struct.
#[cfg(target_os = "linux")]
fn node(entry: &Entry, strings: &Strings, names: &[String]) -> Layout {
    (entry.id, properties(entry, strings, names), Vec::new())
}

// --- the SNI and dbusmenu objects ------------------------------------------------------------

/// The tray icon as `IconPixmap` entries: ARGB32, unpremultiplied, network byte order
/// (`[a, r, g, b]`), which is what panels read.
#[cfg(target_os = "linux")]
fn pixmaps() -> Vec<Pixmap> {
    [TRAY_PNG, TRAY_PNG_2X]
        .into_iter()
        .filter_map(decode)
        .collect()
}

/// Decodes a PNG into one `IconPixmap` entry; a broken embedded icon leaves the list empty rather
/// than taking the shell down.
#[cfg(target_os = "linux")]
fn decode(png: &'static [u8]) -> Option<Pixmap> {
    let mut reader = png::Decoder::new(std::io::Cursor::new(png))
        .read_info()
        .ok()?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        eprintln!("ADA: tray icon is not 8-bit RGBA; the tray shows no icon");
        return None;
    }
    let mut argb = Vec::with_capacity(buf.len());
    for [r, g, b, a] in buf[..info.buffer_size()].as_chunks::<4>().0 {
        argb.extend_from_slice(&[*a, *r, *g, *b]);
    }
    Some((info.width as i32, info.height as i32, argb))
}

/// `org.kde.StatusNotifierItem` at [`ITEM_PATH`].
#[cfg(target_os = "linux")]
struct Item {
    actions: UnboundedSender<Action>,
    tooltip: String,
    icon: Vec<Pixmap>,
    menu: ObjectPath<'static>,
}

#[cfg(target_os = "linux")]
impl Item {
    fn new(strings: &Strings, actions: UnboundedSender<Action>) -> Option<Self> {
        Some(Self {
            actions,
            tooltip: strings.tooltip.to_owned(),
            icon: pixmaps(),
            menu: ObjectPath::try_from(MENU_PATH).ok()?,
        })
    }

    /// Posts one entry to the shell; a dead channel only means the app is leaving.
    fn choose(&self, action: Action) {
        let _ = self.actions.unbounded_send(action);
    }
}

#[cfg(target_os = "linux")]
#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl Item {
    #[zbus(property(emits_changed_signal = "const"))]
    fn category(&self) -> String {
        "ApplicationStatus".into()
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn id(&self) -> String {
        ID.into()
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn title(&self) -> String {
        TITLE.into()
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn status(&self) -> String {
        "Active".into()
    }

    /// X11 window id, unknown to GPUI from here; 0 tells the host not to look one up.
    #[zbus(property(emits_changed_signal = "const"))]
    fn window_id(&self) -> i32 {
        0
    }

    /// The item carries pixels, not a themed icon, so the name is empty.
    #[zbus(property(emits_changed_signal = "const"))]
    fn icon_name(&self) -> String {
        String::new()
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn icon_pixmap(&self) -> Vec<Pixmap> {
        self.icon.clone()
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn icon_theme_path(&self) -> String {
        String::new()
    }

    /// `(icon name, icon pixmaps, title, subtitle)`: the legacy `setToolTip` text is the title.
    #[zbus(property(emits_changed_signal = "const"))]
    fn tool_tip(&self) -> ToolTip {
        (
            String::new(),
            self.icon.clone(),
            self.tooltip.clone(),
            String::new(),
        )
    }

    /// A primary click opens the window (`tray.on("click")`), so the host activates rather than
    /// opening the menu. A panel reads this as "the left click is the menu": `true` would make
    /// Plasma open the dbusmenu on a left click too, and the legacy opens the window.
    #[zbus(property(emits_changed_signal = "const"))]
    fn item_is_menu(&self) -> bool {
        false
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn menu(&self) -> ObjectPath<'static> {
        self.menu.clone()
    }

    /// The legacy `tray.on("click")`: show and focus the window.
    fn activate(&self, _x: i32, _y: i32) {
        self.choose(Action::Open);
    }

    fn secondary_activate(&self, _x: i32, _y: i32) {}

    /// The fallback for a host that cannot read a `com.canonical.dbusmenu`: our menu only exists
    /// there ([`Menu`] at [`MENU_PATH`]), so the entry list is not repeated as a second surface.
    /// Plasma never calls this while `Menu` answers; a call is logged so the case is visible.
    fn context_menu(&self, _x: i32, _y: i32) {
        eprintln!("ADA: tray: a host asked for ContextMenu; the menu is offered over dbusmenu");
    }

    fn scroll(&self, _delta: i32, _orientation: String) {}

    /// Wayland panels hand an activation token before a click; the tray's Open activates the
    /// window itself, so the token is not needed.
    fn provide_xdg_activation_token(&self, _token: String) {}
}

/// `com.canonical.dbusmenu` at [`MENU_PATH`].
#[cfg(target_os = "linux")]
struct Menu {
    actions: UnboundedSender<Action>,
    strings: &'static Strings,
}

#[cfg(target_os = "linux")]
impl Menu {
    fn new(strings: &'static Strings, actions: UnboundedSender<Action>) -> Self {
        Self { actions, strings }
    }

    /// The layout `GetLayout` answers with: the asked node and, while `depth` allows it, its
    /// children nested as variants of the same struct. Depth -1 is everything, 0 is the asked item
    /// alone, anything else is that many levels (our tree is one level, so 1 and -1 answer alike).
    /// `None` for an id the menu does not have.
    fn layout(&self, parent: i32, depth: i32, names: &[String]) -> Option<Layout> {
        let root = parent == 0;
        let properties = if root {
            root_properties(names)
        } else {
            let entry = MENU.iter().find(|entry| entry.id == parent)?;
            properties(entry, self.strings, names)
        };
        let children = if depth == 0 || !root {
            Vec::new()
        } else {
            MENU.iter()
                .map(|entry| Value::from(node(entry, self.strings, names)))
                .collect()
        };
        Some((parent, properties, children))
    }

    /// Posts the entry `id` names, when the host reported a click on it.
    fn choose(&self, id: i32, event_id: &str) {
        if event_id != "clicked" {
            return;
        }
        if let Some(action) = Action::from_menu_id(id) {
            let _ = self.actions.unbounded_send(action);
        }
    }

    /// The properties of one id, or of every id when `ids` is empty.
    fn group(&self, ids: &[i32], names: &[String]) -> Vec<(i32, HashMap<String, Value<'static>>)> {
        if ids.is_empty() {
            let mut out = vec![(0, root_properties(names))];
            out.extend(
                MENU.iter()
                    .map(|entry| (entry.id, properties(entry, self.strings, names))),
            );
            return out;
        }
        ids.iter()
            .filter_map(|id| {
                if *id == 0 {
                    return Some((0, root_properties(names)));
                }
                MENU.iter()
                    .find(|entry| entry.id == *id)
                    .map(|entry| (entry.id, properties(entry, self.strings, names)))
            })
            .collect()
    }
}

#[cfg(target_os = "linux")]
#[zbus::interface(name = "com.canonical.dbusmenu")]
impl Menu {
    #[zbus(property(emits_changed_signal = "const"))]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn text_direction(&self) -> String {
        "ltr".into()
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn status(&self) -> String {
        "normal".into()
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }

    /// The one struct a panel decodes as `DBusMenuLayoutItem`: `(u(ia{sv}av))`. An unknown id is
    /// an error rather than an empty list, so a host that asked for the wrong node sees it.
    #[zbus(out_args("revision", "layout"))]
    fn get_layout(
        &self,
        parent_id: i32,
        recursion_depth: i32,
        property_names: Vec<String>,
    ) -> zbus::fdo::Result<(u32, Layout)> {
        let revision = u32::try_from(MENU.len()).unwrap_or(1);
        self.layout(parent_id, recursion_depth, &property_names)
            .map(|layout| (revision, layout))
            .ok_or_else(|| zbus::fdo::Error::InvalidArgs(format!("no menu item {parent_id}")))
    }

    #[zbus(out_args("properties"))]
    fn get_group_properties(
        &self,
        ids: Vec<i32>,
        property_names: Vec<String>,
    ) -> Vec<(i32, HashMap<String, Value<'static>>)> {
        self.group(&ids, &property_names)
    }

    #[zbus(out_args("value"))]
    fn get_property(&self, id: i32, name: String) -> zbus::fdo::Result<Value<'static>> {
        let names = vec![name.clone()];
        self.group(&[id], &names)
            .into_iter()
            .next()
            .and_then(|(_, mut properties)| properties.remove(&name))
            .ok_or_else(|| zbus::fdo::Error::InvalidArgs(format!("no {name} on menu item {id}")))
    }

    /// The host reports a chosen entry here (`eventId` is `clicked` for a menu click).
    fn event(&self, id: i32, event_id: String, _data: OwnedValue, _timestamp: u32) {
        self.choose(id, &event_id);
    }

    fn event_group(&self, events: Vec<(i32, String, OwnedValue, u32)>) -> Vec<i32> {
        for (id, event_id, _, _) in events {
            self.choose(id, &event_id);
        }
        // No id failed: the separator and the root simply choose nothing.
        Vec::new()
    }

    /// The menu never changes, so the host needs no update before showing it.
    fn about_to_show(&self, _id: i32) -> bool {
        false
    }

    #[zbus(out_args("updates_needed", "id_errors"))]
    fn about_to_show_group(&self, _ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        (Vec::new(), Vec::new())
    }
}

// --- the control object -----------------------------------------------------------------------

/// `dev.ada.Control` at [`CONTROL_PATH`]: the two actions the launcher's desktop entry
/// offers. It posts the same entries the menu does, so the shell has one handler.
#[cfg(target_os = "linux")]
struct Control {
    actions: UnboundedSender<Action>,
}

#[cfg(target_os = "linux")]
impl Control {
    fn choose(&self, action: Action) {
        let _ = self.actions.unbounded_send(action);
    }
}

#[cfg(target_os = "linux")]
#[zbus::interface(name = "dev.ada.Control")]
impl Control {
    /// `ada --open`: bring the running window forward.
    fn open(&self) {
        self.choose(Action::Open);
    }

    /// `ada --quit`: end the running app through the same path as the tray's Quit.
    fn quit(&self) {
        self.choose(Action::Quit);
    }
}

// --- the thread ------------------------------------------------------------------------------

/// A running tray. Holds the channel that stops it and its thread.
pub struct Tray {
    stop: Option<std::sync::mpsc::Sender<()>>,
    join: Option<std::thread::JoinHandle<()>>,
    /// Set while the item is registered with a `org.kde.StatusNotifierWatcher`. The close paths read
    /// it: a window is only hidden when a panel really has the icon to bring it back.
    registered: Arc<AtomicBool>,
    /// The bus name the item is published under, for the log and the smoke test.
    pub bus_name: String,
}

impl Tray {
    /// Whether a panel currently shows the item. `false` when there is no session bus, no watcher,
    /// or the watcher refused the registration.
    pub fn registered(&self) -> bool {
        self.registered.load(Ordering::Relaxed)
    }

    /// The same flag for a caller that cannot hold the handle (the platform close callback runs
    /// before the shell entity exists): hiding is only allowed while it is set.
    #[allow(dead_code)]
    pub fn registration(&self) -> Arc<AtomicBool> {
        self.registered.clone()
    }

    /// Signals the tray thread and waits for it, so the bus name is gone before the app exits.
    pub fn stop(&mut self) {
        self.registered.store(false, Ordering::Relaxed);
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
            eprintln!("ADA: tray {} stopped", self.bus_name);
        }
    }
}

impl Drop for Tray {
    /// A handle dropped without `stop` (an error path) only signals: joining here would wait on
    /// the UI thread.
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

/// Starts the tray on its own thread. `language` is the saved interface language already resolved
/// (`crate::nsh::start_locale`); entries arrive on `actions`.
///
/// Never fails: a machine without a session bus, or a bus that refuses the connection, logs it and
/// leaves the app running without a tray (and [`Tray::registered`] stays `false`, so closing quits).
pub fn start(language: &str, actions: UnboundedSender<Action>) -> Tray {
    start_on(None, language, actions)
}

/// [`start`] against an explicit bus address; `None` is the session bus. The smoke test uses it to
/// run against a private `dbus-daemon` without touching the user's session.
#[cfg(target_os = "linux")]
pub(crate) fn start_on(
    address: Option<String>,
    language: &str,
    actions: UnboundedSender<Action>,
) -> Tray {
    let texts = strings(language);
    let bus_name = format!("{BUS_PREFIX}-{}-1", std::process::id());
    let (stop, stopped) = std::sync::mpsc::channel();
    let registered = Arc::new(AtomicBool::new(false));
    let thread_bus = bus_name.clone();
    let thread_registered = registered.clone();
    let join = std::thread::Builder::new()
        .name("ada-tray".into())
        .spawn(move || run(address, texts, actions, stopped, thread_bus, thread_registered))
        .map_err(|error| eprintln!("ADA: tray thread not started: {error}"))
        .ok();
    if join.is_none() {
        eprintln!("ADA: tray unavailable: the thread could not be created");
    }
    Tray {
        stop: Some(stop),
        join,
        registered,
        bus_name,
    }
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn start_on(
    _address: Option<String>,
    _language: &str,
    _actions: UnboundedSender<Action>,
) -> Tray {
    eprintln!(
        "ADA: tray disabled: the Rust host tray uses StatusNotifierItem/zbus on Linux only; the NSH platform tray is not wired in this host yet"
    );
    Tray {
        stop: None,
        join: None,
        registered: Arc::new(AtomicBool::new(false)),
        bus_name: String::new(),
    }
}

#[cfg(target_os = "linux")]
fn run(
    address: Option<String>,
    texts: &'static Strings,
    actions: UnboundedSender<Action>,
    stopped: Receiver<()>,
    bus_name: String,
    registered: Arc<AtomicBool>,
) {
    let Some(item) = Item::new(texts, actions.clone()) else {
        return;
    };
    let menu = Menu::new(texts, actions.clone());
    let control = Control { actions };
    let builder = match &address {
        Some(address) => zbus::blocking::connection::Builder::address(address.as_str()),
        None => zbus::blocking::connection::Builder::session(),
    };
    let connection = match builder {
        Ok(builder) => builder
            // A watcher that stops answering must not hold the tray thread (or its shutdown).
            .method_timeout(Duration::from_secs(5))
            .name(bus_name.as_str())
            .and_then(|builder| builder.serve_at(ITEM_PATH, item))
            .and_then(|builder| builder.serve_at(MENU_PATH, menu))
            .and_then(|builder| builder.serve_at(CONTROL_PATH, control))
            .and_then(|builder| builder.build()),
        Err(error) => Err(error),
    };
    let connection = match connection {
        Ok(connection) => connection,
        Err(error) => {
            eprintln!("ADA: tray unavailable: {error}");
            return;
        }
    };
    // The launcher's actions call this name. `DoNotQueue`: an instance that already owns it keeps
    // it, and this one simply is not the one `--quit` reaches.
    match connection.request_name_with_flags(
        CONTROL_NAME,
        zbus::fdo::RequestNameFlags::DoNotQueue.into(),
    ) {
        Ok(_) => eprintln!("ADA: {CONTROL_INTERFACE} at {CONTROL_PATH} ({CONTROL_NAME})"),
        Err(error) => eprintln!("ADA: control object unavailable: {error}"),
    }
    eprintln!(
        "ADA: tray item {bus_name}: {ITEM_INTERFACE} at {ITEM_PATH}, {MENU_INTERFACE} at {MENU_PATH}"
    );
    // A watcher can appear later (a panel that starts after the app) and a panel that restarts
    // asks again; the owner name says which watcher is there.
    let mut watcher: Option<String> = None;
    let mut ticks = 0u32;
    loop {
        // One owner lookup every ~1.5 s keeps the shutdown wait under 300 ms.
        if ticks.is_multiple_of(5) {
            let owner = watcher_owner(&connection);
            if owner != watcher {
                match &owner {
                    Some(_) => register(&connection, &bus_name, &registered),
                    None => {
                        if watcher.is_some() {
                            eprintln!("ADA: tray: {WATCHER} left the bus");
                        }
                        // No panel, no icon: closing must quit instead of hiding the window.
                        registered.store(false, Ordering::Relaxed);
                    }
                }
                watcher = owner;
            }
        }
        ticks = ticks.wrapping_add(1);
        match stopped.recv_timeout(Duration::from_millis(300)) {
            Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    registered.store(false, Ordering::Relaxed);
    let _ = connection.release_name(CONTROL_NAME);
    let _ = connection.release_name(bus_name.as_str());
}

/// The unique name owning the watcher's well-known name, `None` when no watcher is running.
#[cfg(target_os = "linux")]
fn watcher_owner(connection: &zbus::blocking::Connection) -> Option<String> {
    let dbus = zbus::blocking::fdo::DBusProxy::new(connection).ok()?;
    let name = zbus::names::BusName::try_from(WATCHER).ok()?;
    dbus.get_name_owner(name)
        .ok()
        .map(|owner| owner.to_string())
}

/// Tells the watcher about the item under `bus_name` (`RegisterStatusNotifierItem`), and records
/// whether it accepted: a refused registration is no icon, so no hiding.
#[cfg(target_os = "linux")]
fn register(
    connection: &zbus::blocking::Connection,
    bus_name: &str,
    registered: &AtomicBool,
) {
    match connection.call_method(
        Some(WATCHER),
        WATCHER_PATH,
        Some(WATCHER),
        "RegisterStatusNotifierItem",
        &(bus_name,),
    ) {
        Ok(_) => {
            registered.store(true, Ordering::Relaxed);
            eprintln!("ADA: tray registered with {WATCHER}");
        }
        Err(error) => {
            registered.store(false, Ordering::Relaxed);
            eprintln!("ADA: tray: {WATCHER} refused the item: {error}");
        }
    }
}

// --- the launcher's actions -------------------------------------------------------------------

/// Calls one method of the running instance's control object (`Open` or `Quit`), against the
/// session bus. `Ok(())` means the running app received it; the caller of `--open` and `--quit`
/// only logs the failure and never starts a second instance to do the same thing.
#[cfg(target_os = "linux")]
fn control_call(method: &str, address: Option<&str>) -> zbus::Result<()> {
    let builder = match address {
        Some(address) => zbus::blocking::connection::Builder::address(address),
        None => zbus::blocking::connection::Builder::session(),
    }?;
    let connection = builder.method_timeout(Duration::from_secs(2)).build()?;
    let proxy = zbus::blocking::Proxy::new(
        &connection,
        CONTROL_NAME,
        CONTROL_PATH,
        CONTROL_INTERFACE,
    )?;
    proxy.call_method(method, &())?;
    Ok(())
}

/// `ada --quit`: tells the running app to quit. `false` when no instance answered (nothing to do).
pub fn quit_running() -> bool {
    #[cfg(target_os = "linux")]
    {
        match control_call("Quit", None) {
            Ok(()) => true,
            Err(error) => {
                eprintln!("ADA: no running instance answered Quit: {error}");
                false
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// `ada --open`: brings the running window forward. `false` when no instance answered, and the
/// caller starts the app normally.
pub fn open_running() -> bool {
    #[cfg(target_os = "linux")]
    {
        match control_call("Open", None) {
            Ok(()) => true,
            Err(error) => {
                eprintln!("ADA: no running instance answered Open: {error}");
                false
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

