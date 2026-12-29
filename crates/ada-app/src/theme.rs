//! ADA architecture §8 palette and the eleven legacy themes.
//!
//! Night Owl is the ADA palette. The other ten are the same ten tokens taken from each theme's
//! published editor colours (background, sidebar, accent, ANSI green/yellow/red). The legacy app
//! derived them from the Shiki theme files at runtime; here they are fixed values, so they are an
//! approximation of that mapping, not a copy of it.
use std::sync::Mutex;

/// The CSS `font-sans` stack for `uiFont = system`: SF Pro comes first so macOS uses the system
/// family explicitly, Segoe UI covers Windows and the generic families cover Linux and the rest.
pub const FONT_SANS: &str = crate::fonts::UI_SYSTEM_STACK;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub dark: bool,
    /// The window and the outermost chrome.
    pub background: u32,
    /// Panels.
    pub surface: u32,
    /// Raised cards, inputs and the selected rail entry.
    pub card: u32,
    pub popover: u32,
    pub muted: u32,
    pub accent: u32,
    pub input: u32,
    /// Hover and active fills.
    pub hover: u32,
    pub primary: u32,
    pub success: u32,
    pub warning: u32,
    pub destructive: u32,
    pub text: u32,
    pub muted_text: u32,
    pub border: u32,
    /// The third chart token (`--chart-3`): Night Owl's violet, the warning elsewhere.
    pub chart_3: u32,
    /// The fourth chart token (`--chart-4`): Night Owl's warning, the destructive elsewhere.
    pub chart_4: u32,
}

impl Palette {
    pub const NIGHT_OWL: Self = Self {
        dark: true,
        background: 0x0b111b,
        surface: 0x101826,
        card: 0x151f30,
        popover: 0x1a263b,
        muted: 0x182336,
        accent: 0x1f2f47,
        input: 0x0d1522,
        hover: 0x243652,
        primary: 0x6ea8ff,
        success: 0x7ee787,
        warning: 0xf2cc60,
        destructive: 0xff7b72,
        text: 0xe6edf7,
        muted_text: 0x8ea1bd,
        border: 0x26354d,
        chart_3: 0xc297ff,
        chart_4: 0xf2cc60,
    };

    /// The text colour on a `primary` fill.
    pub fn primary_foreground(&self) -> u32 {
        if self.dark { self.background } else { 0xffffff }
    }

    /// The palette of a legacy theme id; an unknown id is Night Owl.
    pub fn for_theme(id: &str) -> Self {
        let dark = |background,
                    surface,
                    card,
                    hover,
                    primary,
                    success,
                    warning,
                    destructive,
                    text,
                    muted,
                    border| Self {
            dark: true,
            background,
            surface,
            card,
            popover: card,
            muted: card,
            accent: hover,
            input: card,
            hover,
            primary,
            success,
            warning,
            destructive,
            text,
            muted_text: muted,
            border,
            chart_3: warning,
            chart_4: destructive,
        };
        let light = |background,
                     surface,
                     card,
                     hover,
                     primary,
                     success,
                     warning,
                     destructive,
                     text,
                     muted,
                     border| Self {
            dark: false,
            ..dark(
                background,
                surface,
                card,
                hover,
                primary,
                success,
                warning,
                destructive,
                text,
                muted,
                border,
            )
        };
        match id {
            "night-owl-light" => {
                // The light Night Owl keeps its parent's chart pair: the violet third token and the
                // warning fourth, as the legacy theme JSON did in both appearances.
                let mut palette = light(
                    0xf0f0f0, 0xfbfbfb, 0xf0f0f0, 0xe0e7ea, 0x3366d1, 0x08916a, 0x9a6700, 0xca322e,
                    0x403f53, 0x6c6b80, 0xd9d9d9,
                );
                palette.chart_3 = 0xbc82ff;
                palette.chart_4 = palette.warning;
                palette
            }
            "one-dark-pro" => dark(
                0x21252b, 0x282c34, 0x2c313a, 0x3a3f4b, 0x61afef, 0x98c379, 0xe5c07b, 0xe37981,
                0xabb2bf, 0x939aa8, 0x3e4451,
            ),
            "dracula" => dark(
                0x21222c, 0x282a36, 0x343746, 0x44475a, 0xbd93f9, 0x50fa7b, 0xf1fa8c, 0xff7979,
                0xf8f8f2, 0xb6b9d3, 0x44475a,
            ),
            "github-dark" => dark(
                0x010409, 0x0d1117, 0x161b22, 0x21262d, 0x58a6ff, 0x3fb950, 0xd29922, 0xf85149,
                0xe6edf3, 0x8b949e, 0x30363d,
            ),
            "github-light" => light(
                0xf6f8fa, 0xffffff, 0xf6f8fa, 0xeaeef2, 0x0969da, 0x1a7f37, 0x9a6700, 0xcf222e,
                0x24292f, 0x57606a, 0xd0d7de,
            ),
            "solarized-dark" => dark(
                0x00212b, 0x002b36, 0x073642, 0x0d4655, 0x268bd2, 0x859900, 0xb58900, 0xe87775,
                0x93a1a1, 0x8d9d9f, 0x0f4a58,
            ),
            "solarized-light" => light(
                0xeee8d5, 0xfdf6e3, 0xeee8d5, 0xe4dcc4, 0x1d6ca2, 0x859900, 0x946c00, 0xc82421,
                0x586e75, 0x5a696e, 0xd3cbb7,
            ),
            "tokyo-night" => dark(
                0x16161e, 0x1a1b26, 0x1f2335, 0x292e42, 0x7aa2f7, 0x9ece6a, 0xe0af68, 0xf7768e,
                0xc0caf5, 0x9aa5ce, 0x2f334d,
            ),
            "catppuccin-mocha" => dark(
                0x11111b, 0x1e1e2e, 0x28283c, 0x313244, 0x89b4fa, 0xa6e3a1, 0xf9e2af, 0xf38ba8,
                0xcdd6f4, 0xa6adc8, 0x45475a,
            ),
            "vitesse-dark" => dark(
                0x0f0f0f, 0x121212, 0x181818, 0x222222, 0x4d9375, 0x80a665, 0xe6cc77, 0xcb7676,
                0xdbd7ca, 0x959083, 0x2a2a2a,
            ),
            _ => Self::NIGHT_OWL,
        }
    }
}

static CURRENT: Mutex<Palette> = Mutex::new(Palette::NIGHT_OWL);



pub fn set_current(palette: Palette) {
    *CURRENT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = palette;
}

/// What the Appearance settings change in the native and NSH surfaces.
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    pub palette: Palette,
    pub theme_id: String,
    /// The root font size in px (14, 16 or 18); 16 is the 1.0 scale.
    pub font_size: f32,
    pub corner_radius: f32,
    pub ui_font: String,
    /// The terminal family (`terminalFont`); falls back to [`Self::mono_font`] when absent.
    pub terminal_font: String,
    /// Legacy `monoFont` value kept as compatibility fallback.
    pub mono_font: String,
    pub compact: bool,
    pub language: String,
}

impl Look {
    /// Session-only QA override, read once by the startup path; settings stay untouched.
    pub fn from_startup_settings(settings: &serde_json::Value) -> Self {
        static THEME_OVERRIDE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
        Self::with_theme_override(
            settings,
            THEME_OVERRIDE
                .get_or_init(|| std::env::var("ADA_THEME").ok())
                .as_deref(),
        )
    }

    fn with_theme_override(settings: &serde_json::Value, theme: Option<&str>) -> Self {
        let mut look = Self::from_settings(settings);
        if let Some(id) =
            theme.filter(|id| crate::settings::THEMES.iter().any(|(known, _)| known == id))
        {
            look.theme_id = id.to_owned();
            look.palette = Palette::for_theme(id);
        }
        look
    }

    pub fn from_settings(settings: &serde_json::Value) -> Self {
        let text = |key: &str, fallback: &str| {
            settings
                .get(key)
                .and_then(serde_json::Value::as_str)
                .unwrap_or(fallback)
                .to_owned()
        };
        let number = |key: &str, fallback: f64| {
            settings
                .get(key)
                .and_then(serde_json::Value::as_f64)
                .unwrap_or(fallback)
        };
        let theme_id = text("theme", "night-owl");
        let ui_font = crate::fonts::normalize_ui_font(&text("uiFont", "system"));
        let mono_font = text("monoFont", "cascadia");
        let terminal_font = match settings.get("terminalFont").and_then(serde_json::Value::as_str)
        {
            Some(value) => crate::fonts::normalize_terminal_font(value),
            None => crate::fonts::normalize_terminal_font(&mono_font),
        };
        Self {
            palette: Palette::for_theme(&theme_id),
            theme_id,
            font_size: number("uiFontSize", 16.0) as f32,
            corner_radius: number("cornerRadius", 12.0) as f32,
            ui_font,
            terminal_font,
            mono_font,
            compact: text("density", "comfortable") == "compact",
            language: text("language", "system"),
        }
    }

    /// NSH's text scale: `uiFontSize` relative to the 16 px default.
    pub fn font_scale(&self) -> f32 {
        self.font_size / 16.0
    }

    /// The CSS `font-sans` stack for the chosen `uiFont`. A named family is quoted ahead of the
    /// system stack (`SF Pro` on macOS, `Segoe UI` on Windows, `system-ui` on Linux).
    pub fn sans_family(&self) -> String {
        if self.ui_font == crate::fonts::FONT_SYSTEM {
            FONT_SANS.to_owned()
        } else {
            crate::fonts::ui_font_stack(&self.ui_font)
        }
    }

    /// The CSS `font-mono` stack for the chosen `terminalFont` (`system`/`meslo` use the real
    /// family of the embedded Meslo `.ttf` files; any other family is quoted ahead of it), with
    /// Menlo/Monaco/SF Mono as the real monospace fallbacks.
    pub fn mono_family(&self) -> String {
        crate::fonts::terminal_font_stack(&self.terminal_font)
    }
}

pub fn apply(look: &Look) {
    set_current(look.palette);
}

/// The same ADA tokens as a shadcn/ui theme file, which `AppView::set_theme_overrides` gives the
/// embedded NSH views: one palette (architecture §8). The corner radius and the
/// monospace family come from the Appearance settings.
pub fn nsh_theme_json(look: &Look) -> String {
    let p = look.palette;
    let (background, card, text, muted, border) = (p.background, p.card, p.text, p.muted, p.border);
    let (popover, accent, input, muted_text) = (p.popover, p.accent, p.input, p.muted_text);
    let (success, warning) = (p.success, p.warning);
    let (primary, primary_fg, destructive) = (p.primary, p.primary_foreground(), p.destructive);
    let (chart_3, chart_4) = (p.chart_3, p.chart_4);
    let vars = format!(
        r##"{{
      "background": "#{background:06x}",
      "foreground": "#{text:06x}",
      "card": "#{card:06x}",
      "card-foreground": "#{text:06x}",
      "popover": "#{popover:06x}",
      "popover-foreground": "#{text:06x}",
      "primary": "#{primary:06x}",
      "primary-foreground": "#{primary_fg:06x}",
      "secondary": "#{card:06x}",
      "secondary-foreground": "#{text:06x}",
      "muted": "#{muted:06x}",
      "muted-foreground": "#{muted_text:06x}",
      "accent": "#{accent:06x}",
      "accent-foreground": "#{text:06x}",
      "destructive": "#{destructive:06x}",
      "success": "#{success:06x}",
      "warning": "#{warning:06x}",
      "chart-1": "#{primary:06x}",
      "chart-2": "#{success:06x}",
      "chart-3": "#{chart_3:06x}",
      "chart-4": "#{chart_4:06x}",
      "border": "#{border:06x}",
      "input": "#{input:06x}",
      "ring": "#{primary:06x}"
    }}"##
    );
    let radius = format!("{}rem", look.corner_radius / 16.0);
    let sans = serde_json::to_string(&look.sans_family())
        .unwrap_or_else(|_| "\"system-ui, sans-serif\"".to_owned());
    let mono = serde_json::to_string(&look.mono_family())
        .unwrap_or_else(|_| "\"monospace\"".to_owned());
    format!(
        r#"{{"name":"ADA","cssVars":{{"theme":{{"radius":"{radius}","font-sans":{sans},"font-mono":{mono}}},"light":{vars},"dark":{vars}}}}}"#
    )
}




