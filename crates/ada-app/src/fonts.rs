//! ADA fonts: the terminal Meslo embedded in the executable, the CSS stacks the
//! theme gives to NSH and the real catalog of families installed on the OS.
//!
//! `src/renderer/src/components/panels/TerminalPanel.tsx` paints the terminal with
//! `"MesloLGS NF", "MesloLGM Nerd Font Mono", "Cascadia Mono", ui-monospace, monospace`, and
//! `src/renderer/src/index.css` serves the four styles with `@font-face` from
//! `./assets/fonts`. Here the four `.ttf` files travel in the binary (byte for byte the legacy ones), so
//! a machine without the font installed paints the same: no fontconfig involved.
//!
//! The CSS alias `MesloLGS NF` is not a real family: the files declare
//! `MesloLGM Nerd Font Mono` in their `name` table (nameID 1), which is what GPUI resolves against. That
//! is why the primary family is that one and the cascade starts with that real name.
use std::collections::BTreeSet;
use std::sync::OnceLock;

/// The four styles, byte for byte from `views/assets/fonts`.
#[allow(dead_code)]
pub(crate) const MESLO_STYLES: [&[u8]; 4] = [
    include_bytes!("../../../views/assets/fonts/MesloLGS-NF-Regular.ttf"),
    include_bytes!("../../../views/assets/fonts/MesloLGS-NF-Bold.ttf"),
    include_bytes!("../../../views/assets/fonts/MesloLGS-NF-Italic.ttf"),
    include_bytes!("../../../views/assets/fonts/MesloLGS-NF-BoldItalic.ttf"),
];

/// The family the four files declare (nameID 1 of their `name` table).
#[allow(dead_code)]
pub(crate) const MESLO_FAMILY: &str = "MesloLGM Nerd Font Mono";

/// The setting value for the embedded Meslo (the UI label is `MesloLGS NF`).
pub(crate) const FONT_MESLO: &str = "meslo";
/// The setting value that follows the OS system or the embedded Meslo depending on the field.
pub(crate) const FONT_SYSTEM: &str = "system";

/// The `font-sans` stack for `uiFont = system`: SF Pro comes first so macOS uses the system
/// family explicitly, Segoe UI covers Windows and the generic families cover Linux and the rest.
pub(crate) const UI_SYSTEM_STACK: &str =
    "\"SF Pro Text\", \"SF Pro Display\", \"Segoe UI Variable\", \"Segoe UI\", system-ui, sans-serif";

/// The `font-mono` stack for `terminalFont = system`/`meslo`: the real family of the embedded
/// Meslo `.ttf` files, then the macOS/Unix fallbacks and the generic family.
pub(crate) const MESLO_STACK: &str =
    "\"MesloLGM Nerd Font Mono\", Menlo, Monaco, \"SF Mono\", monospace";

/// How many families Settings offers at most per list, `system`/`meslo` included.
const MAX_FAMILIES: usize = 300;

/// The legacy ids the old Settings offered, mapped to the family name their font files declare.
const LEGACY_FAMILIES: [(&str, &str); 6] = [
    ("inter", "Inter"),
    ("geist", "Geist"),
    ("cascadia", "Cascadia Mono"),
    ("jetbrains", "JetBrains Mono"),
    ("fira", "Fira Code"),
    ("ibm", "IBM Plex Mono"),
];

/// The families installed on the OS, separated by each face's `monospaced` flag:
/// `ui` for the interface and `mono` for the terminal, with `system` first and `meslo` after in
/// the terminal list.
#[derive(Debug)]
pub(crate) struct FontCatalog {
    pub ui: Vec<String>,
    pub mono: Vec<String>,
}

/// The process catalog: enumerating OS fonts is done only once.
pub(crate) fn font_catalog() -> &'static FontCatalog {
    static CATALOG: OnceLock<FontCatalog> = OnceLock::new();
    CATALOG.get_or_init(load_font_catalog)
}

fn load_font_catalog() -> FontCatalog {
    let (ui_families, mono_families) =
        match std::panic::catch_unwind(load_system_fonts_into_lists) {
            Ok(Some(lists)) => lists,
            Ok(None) | Err(_) => (Vec::new(), Vec::new()),
        };
    let mut ui = Vec::with_capacity(ui_families.len().min(MAX_FAMILIES - 1) + 1);
    ui.push(FONT_SYSTEM.to_owned());
    for name in ui_families {
        if ui.len() >= MAX_FAMILIES {
            break;
        }
        ui.push(name);
    }
    let mut mono = Vec::with_capacity(mono_families.len().min(MAX_FAMILIES - 2) + 2);
    mono.push(FONT_SYSTEM.to_owned());
    mono.push(FONT_MESLO.to_owned());
    for name in mono_families {
        if mono.len() >= MAX_FAMILIES {
            break;
        }
        if name == FONT_SYSTEM || name == FONT_MESLO {
            continue;
        }
        mono.push(name);
    }
    FontCatalog { ui, mono }
}

/// Enumerates the installed faces once. Returns `None` when the database cannot be read; the
/// caller then keeps the safe `system`/`meslo` fallback instead of failing start-up.
fn load_system_fonts_into_lists() -> Option<(Vec<String>, Vec<String>)> {
    let mut db = fontdb::Database::new();
    db.load_system_fonts();
    let mut ui = BTreeSet::new();
    let mut mono = BTreeSet::new();
    for face in db.faces() {
        // The first name is the English US family (nameID 16 or 1); the rest are localized
        // duplicates of the same family.
        let Some((name, _)) = face.families.first() else {
            continue;
        };
        if !is_safe_family_name(name) || name == FONT_SYSTEM || name == FONT_MESLO {
            continue;
        }
        if face.monospaced {
            mono.insert(name.clone());
        } else {
            ui.insert(name.clone());
        }
    }
    Some((ui.into_iter().collect(), mono.into_iter().collect()))
}

/// Whether a family name can be carried safely in a setting and a quoted CSS stack: 1..=100
/// characters, no control characters and no double quote (a backslash is escaped when quoted).
pub(crate) fn is_safe_family_name(name: &str) -> bool {
    let chars = name.chars().count();
    (1..=100).contains(&chars) && !name.chars().any(|c| c.is_control() || c == '"')
}

/// Whether `value` is a valid `uiFont`: `system` or a safe family name. `meslo` is the embedded
/// terminal-only alias and is not accepted for the interface.
pub(crate) fn is_valid_ui_font(value: &str) -> bool {
    value == FONT_SYSTEM || (value != FONT_MESLO && is_safe_family_name(value))
}

/// Whether `value` is a valid `terminalFont`: `system`, `meslo` or a safe family name.
pub(crate) fn is_valid_terminal_font(value: &str) -> bool {
    value == FONT_SYSTEM || value == FONT_MESLO || is_safe_family_name(value)
}

/// Whether `family` is installed in the OS (in either catalogue).
pub(crate) fn installed_family(family: &str) -> bool {
    let catalog = font_catalog();
    catalog.ui.iter().any(|name| name == family) || catalog.mono.iter().any(|name| name == family)
}

/// The real family of a legacy setting id (`inter`, `geist`, `cascadia`, `jetbrains`, `fira`,
/// `ibm`), if `id` is one of them.
pub(crate) fn legacy_family(id: &str) -> Option<&'static str> {
    LEGACY_FAMILIES
        .iter()
        .find(|(legacy, _)| *legacy == id)
        .map(|(_, family)| *family)
}

/// Normalises a font value: `system`/`meslo` stay, a legacy id becomes its real family when
/// `installed` says so (or `system` otherwise), a safe family name stays and anything else
/// becomes `system`.
fn normalize_font_value(value: &str, terminal: bool, installed: impl Fn(&str) -> bool) -> String {
    if value == FONT_SYSTEM || (terminal && value == FONT_MESLO) {
        return value.to_owned();
    }
    if let Some(family) = legacy_family(value) {
        return if installed(family) {
            family.to_owned()
        } else {
            FONT_SYSTEM.to_owned()
        };
    }
    let valid = if terminal {
        is_valid_terminal_font(value)
    } else {
        is_valid_ui_font(value)
    };
    if valid {
        value.to_owned()
    } else {
        FONT_SYSTEM.to_owned()
    }
}

/// The stored/selected `uiFont` normalised for this machine.
pub(crate) fn normalize_ui_font(value: &str) -> String {
    normalize_font_value(value, false, installed_family)
}

/// The stored/selected `terminalFont` normalised for this machine.
pub(crate) fn normalize_terminal_font(value: &str) -> String {
    normalize_font_value(value, true, installed_family)
}

fn css_family(name: &str) -> String {
    serde_json::to_string(name).unwrap_or_else(|_| format!("\"{name}\""))
}

/// The CSS `font-sans` stack for the chosen `uiFont` value: `system` is the OS stack and any
/// safe family is quoted ahead of that same native stack so a missing family falls back clearly.
pub(crate) fn ui_font_stack(value: &str) -> String {
    if !is_valid_ui_font(value) || value == FONT_SYSTEM {
        return UI_SYSTEM_STACK.to_owned();
    }
    format!("{}, {UI_SYSTEM_STACK}", css_family(value))
}

/// The CSS `font-mono` stack for the chosen `terminalFont` value: `system`/`meslo` is the
/// embedded Meslo family with its fallbacks; a family is quoted first, with Meslo after it.
pub(crate) fn terminal_font_stack(value: &str) -> String {
    if value == FONT_SYSTEM || value == FONT_MESLO || !is_safe_family_name(value) {
        return MESLO_STACK.to_owned();
    }
    format!(
        "{}, \"MesloLGM Nerd Font Mono\", Menlo, Monaco, monospace",
        css_family(value)
    )
}

