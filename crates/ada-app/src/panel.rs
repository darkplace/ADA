//! The right-hand dock: its state and the local file operations behind its Notes and Work panels.
//!
//! The legacy app keeps one `PanelState` JSON document under the settings key `panel.state`
//! (`active`, `width`, `pinned`); this module reads and writes that same document. The views post
//! `ada.panel.state` with a patch, and `ada.panel.notes` / `ada.panel.work` with one file
//! operation each. Every answer is a host event: `ada.panel.state` carries the stored state, and
//! `ada.panel.reply` carries the result of one file operation, keyed by the `rid` the post named.
//!
//! The panel registry lives here ([`registry`]): the built-ins with the metadata the native
//! rail draws (id, localized title, Lucide mark, tone, rail order) plus one entry per enabled plugin
//! that declares a panel (`plugin:<token>`). The views keep only the body each id renders. The ids
//! the state may persist are the built-ins below plus `plugin:<token>`.
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub use ada_domain::PanelTone;

type DeleteGrants = HashMap<String, (String, String, Instant)>;
static DELETE_GRANTS: OnceLock<Mutex<DeleteGrants>> = OnceLock::new();
fn delete_grants() -> &'static Mutex<DeleteGrants> {
    DELETE_GRANTS.get_or_init(Mutex::default)
}

use ada_store::Store;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};

use crate::{data::AppData, notes, plugins::panel::Summary, work};

pub const STATE_KEY: &str = "panel.state";
pub const STATE: &str = "ada.panel.state";
pub const NOTES: &str = "ada.panel.notes";
pub const WORK: &str = "ada.panel.work";
pub const REPLY: &str = "ada.panel.reply";

/// The dock width the person may choose: the legacy body's `320..=760` (`RightPanel.tsx:381`).
pub const MIN_WIDTH: u16 = 320;
pub const MAX_WIDTH: u16 = 760;
pub const DEFAULT_WIDTH: u16 = 380;
/// One `Ctrl+Alt+Left/Right` press, the legacy `PANEL_STEP` (`panels.ts`).
pub const STEP: u16 = 40;

/// The left sidebar's width and fold, kept apart from `panel.state` (that document is the legacy
/// app's and keeps its shape).
pub const LAYOUT_KEY: &str = "shell.layout";
pub const LEFT_MIN_WIDTH: u16 = 200;
pub const LEFT_MAX_WIDTH: u16 = 520;
pub const LEFT_DEFAULT_WIDTH: u16 = 288;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Layout {
    pub left_width: u16,
    pub left_collapsed: bool,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            left_width: LEFT_DEFAULT_WIDTH,
            left_collapsed: false,
        }
    }
}

impl Layout {
    /// The stored layout, repaired; the default while nothing was stored.
    pub fn load(store: &Store) -> Result<Self, PanelError> {
        let Some(text) = store.settings().get(LAYOUT_KEY)? else {
            return Ok(Self::default());
        };
        let stored: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        Ok(Self {
            left_width: stored
                .get("leftWidth")
                .and_then(Value::as_f64)
                .filter(|n| n.is_finite())
                .map_or(LEFT_DEFAULT_WIDTH, |n| {
                    n.round()
                        .clamp(f64::from(LEFT_MIN_WIDTH), f64::from(LEFT_MAX_WIDTH))
                        as u16
                }),
            left_collapsed: stored
                .get("leftCollapsed")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        })
    }

    pub fn save(&self, store: &Store, now_ms: i64) -> Result<(), PanelError> {
        store
            .settings()
            .set(LAYOUT_KEY, &json!(self).to_string(), now_ms)?;
        Ok(())
    }
}

/// The built-in panels, in rail order.
pub const BUILTIN_IDS: [&str; 19] = [
    "browser",
    "terminal",
    "notes",
    "work",
    "errands",
    "generate",
    "render",
    "game",
    "sculta",
    "builder",
    "viewer",
    "task-plan",
    "task-delegations",
    "task-quality",
    "task-recap",
    "task-log",
    "usage",
    "system",
    "needs-you",
];

/// The default rail pins: the eleven core panels in registry order. Everything else starts
/// unpinned in `More` and can be pinned by the person.
pub const DEFAULT_PINNED_IDS: [&str; 11] = [
    "browser",
    "terminal",
    "notes",
    "work",
    "task-plan",
    "task-delegations",
    "task-quality",
    "task-recap",
    "usage",
    "system",
    "needs-you",
];

/// The four panels default-pinned from version 5 on: version 4 and older documents could not know
/// them and gain them once, in registry order, when missing.
const NEW_DEFAULT_IDS: [&str; 4] = [
    "task-delegations",
    "task-quality",
    "task-recap",
    "needs-you",
];

/// The rail state version. Version 2 pinned the core four and migrated older documents once;
/// version 3 added `usage` and `system` by default; version 4 added `task-plan`; version 5 pins
/// the four task panels (`task-delegations`, `task-quality`, `task-recap`, `needs-you`) by default:
/// version 0/1 documents gain all eleven defaults once, version 2 documents gain `task-plan`,
/// `usage` and `system` then the new four without losing pins or unpins, version 3 documents gain
/// `task-plan` then the new four, version 4 documents keep their pins verbatim and gain the new
/// four once, and version 5 and later are respected verbatim, including an empty `pinned` or one
/// without any default.
pub const RAIL_VERSION: u32 = 5;

/// The `More` menu's built-in groups: task, tools. Everything else (usage, system and plugins) is
/// the third group, "system".
pub const MORE_TASK_IDS: [&str; 6] = [
    "task-plan",
    "task-delegations",
    "task-quality",
    "task-recap",
    "task-log",
    "needs-you",
];
/// The `More` tools group keeps no fixed ids: crafting panels are unpinned by default and enter the
/// rail only when the person pins them.
pub const MORE_TOOLS_IDS: [&str; 0] = [];

const PLUGIN_PREFIX: &str = "plugin:";

/// Where one rail entry comes from: a built-in of the app, or an installed plugin, whose token is
/// the plugin's id (`plugin:<token>` in [`PanelDef::id`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PanelSource {
    Builtin,
    Plugin(String),
}

/// The rail mark of one panel: a bundled Lucide icon, or a plugin's own image inside its installed
/// folder (the manifest's `iconFile`) with the named mark it falls back to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PanelIcon {
    Lucide(&'static str),
    File {
        /// The manifest's relative path (`iconFile`); D3 resolves it against the plugin folder.
        path: String,
        /// The mark the rail draws while that image cannot be loaded.
        fallback: &'static str,
    },
}

/// One panel's title: the built-in table shared by the fourteen interface languages, or the text a
/// plugin's manifest carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PanelTitle {
    /// One text per language code, English first.
    Localized(&'static [(&'static str, &'static str)]),
    Own(String),
}

impl PanelTitle {
    /// The title in `language`; an unknown code reads English, as the legacy fallback did.
    pub fn text(&self, language: &str) -> &str {
        match self {
            Self::Localized(table) => table
                .iter()
                .find(|(code, _)| *code == language)
                .or_else(|| table.iter().find(|(code, _)| *code == "en"))
                .map_or("", |(_, text)| text),
            Self::Own(title) => title,
        }
    }
}

/// One entry of the dock's registry; the native rail draws it and the views render the body its
/// `id` names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelDef {
    /// The stored id: a built-in id or `plugin:<token>`.
    pub id: String,
    pub source: PanelSource,
    pub title: PanelTitle,
    pub icon: PanelIcon,
    pub tone: PanelTone,
    /// The rail position: the legacy built-ins use 10, 20 … 120 (Builder 55), plugins start at 200.
    pub order: i32,
}

impl PanelDef {
    /// This panel's title in `language`.
    pub fn title(&self, language: &str) -> &str {
        self.title.text(language)
    }
}

/// One built-in's title in the fourteen interface languages, in `settings::LANGUAGES` order. The
/// texts are the legacy locales' (`panel.*`, and `builder.title` for the Builder), not the views'
/// own table, which diverged on `system`, `task-plan` and `task-delegations`.
type Titles = [(&'static str, &'static str); 14];

// The legacy `builder.status.needs_you` label, also used by the views.
const TITLE_NEEDS_YOU: Titles = [
    ("en", "Needs you"),
    ("es", "Te necesita"),
    ("ca", "Et necessita"),
    ("fr", "Vous attend"),
    ("pt", "Precisa de ti"),
    ("de", "Braucht dich"),
    ("it", "Ti serve"),
    ("zh", "需要你"),
    ("ja", "あなたが必要"),
    ("ko", "사용자 필요"),
    ("ar", "يحتاجك"),
    ("uk", "Потрібна відповідь"),
    ("ru", "Нужен ответ"),
    ("hi", "आपकी ज़रूरत"),
];

const TITLE_BROWSER: Titles = [
    ("en", "Browser"),
    ("es", "Navegador"),
    ("ca", "Navegador"),
    ("fr", "Navigateur"),
    ("pt", "Navegador"),
    ("de", "Browser"),
    ("it", "Browser"),
    ("zh", "浏览器"),
    ("ja", "ブラウザ"),
    ("ko", "브라우저"),
    ("ar", "المتصفح"),
    ("uk", "Браузер"),
    ("ru", "Браузер"),
    ("hi", "ब्राउज़र"),
];

const TITLE_TERMINAL: Titles = [
    ("en", "Terminal"),
    ("es", "Terminal"),
    ("ca", "Terminal"),
    ("fr", "Terminal"),
    ("pt", "Terminal"),
    ("de", "Terminal"),
    ("it", "Terminale"),
    ("zh", "终端"),
    ("ja", "ターミナル"),
    ("ko", "터미널"),
    ("ar", "الطرفية"),
    ("uk", "Термінал"),
    ("ru", "Терминал"),
    ("hi", "टर्मिनल"),
];

const TITLE_NOTES: Titles = [
    ("en", "Notes"),
    ("es", "Notas"),
    ("ca", "Notes"),
    ("fr", "Notes"),
    ("pt", "Notas"),
    ("de", "Notizen"),
    ("it", "Note"),
    ("zh", "笔记"),
    ("ja", "ノート"),
    ("ko", "노트"),
    ("ar", "الملاحظات"),
    ("uk", "Нотатки"),
    ("ru", "Заметки"),
    ("hi", "नोट्स"),
];

const TITLE_WORK: Titles = [
    ("en", "Work folder"),
    ("es", "Carpeta de trabajo"),
    ("ca", "Carpeta de treball"),
    ("fr", "Dossier de travail"),
    ("pt", "Pasta de trabalho"),
    ("de", "Arbeitsordner"),
    ("it", "Cartella di lavoro"),
    ("zh", "工作文件夹"),
    ("ja", "作業フォルダー"),
    ("ko", "작업 폴더"),
    ("ar", "مجلد العمل"),
    ("uk", "Робоча тека"),
    ("ru", "Рабочая папка"),
    ("hi", "कार्य फ़ोल्डर"),
];

const TITLE_ERRANDS: Titles = [
    ("en", "Errands"),
    ("es", "Encargos"),
    ("ca", "Encàrrecs"),
    ("fr", "Courses"),
    ("pt", "Encomendas"),
    ("de", "Aufträge"),
    ("it", "Incarichi"),
    ("zh", "事务"),
    ("ja", "用事"),
    ("ko", "심부름"),
    ("ar", "التكليفات"),
    ("uk", "Доручення"),
    ("ru", "Поручения"),
    ("hi", "काम"),
];

const TITLE_GENERATE: Titles = [
    ("en", "Generate"),
    ("es", "Generar"),
    ("ca", "Genera"),
    ("fr", "Générer"),
    ("pt", "Gerar"),
    ("de", "Erzeugen"),
    ("it", "Genera"),
    ("zh", "生成"),
    ("ja", "生成"),
    ("ko", "생성"),
    ("ar", "إنشاء"),
    ("uk", "Генерувати"),
    ("ru", "Создать"),
    ("hi", "बनाएँ"),
];

// The Render panel is a declared parity exception.
const TITLE_RENDER: Titles = [
    ("en", "Render"),
    ("es", "Render"),
    ("ca", "Render"),
    ("fr", "Rendu"),
    ("pt", "Renderização"),
    ("de", "Rendern"),
    ("it", "Rendering"),
    ("zh", "渲染"),
    ("ja", "レンダー"),
    ("ko", "렌더링"),
    ("ar", "التصيير"),
    ("uk", "Рендер"),
    ("ru", "Рендер"),
    ("hi", "रेंडर"),
];

// Legacy: builder.destination.Games.
const TITLE_GAME: Titles = [
    ("en", "Game"),
    ("es", "Juego"),
    ("ca", "Joc"),
    ("fr", "Jeu"),
    ("pt", "Jogo"),
    ("de", "Spiel"),
    ("it", "Gioco"),
    ("zh", "游戏"),
    ("ja", "ゲーム"),
    ("ko", "게임"),
    ("ar", "لعبة"),
    ("uk", "Гра"),
    ("ru", "Игра"),
    ("hi", "गेम"),
];

// Brand name: written the same in every interface language.
const TITLE_SCULTA: Titles = [
    ("en", "Sculta"),
    ("es", "Sculta"),
    ("ca", "Sculta"),
    ("fr", "Sculta"),
    ("pt", "Sculta"),
    ("de", "Sculta"),
    ("it", "Sculta"),
    ("zh", "Sculta"),
    ("ja", "Sculta"),
    ("ko", "Sculta"),
    ("ar", "Sculta"),
    ("uk", "Sculta"),
    ("ru", "Sculta"),
    ("hi", "Sculta"),
];

const TITLE_BUILDER: Titles = [
    ("en", "Builder"),
    ("es", "Builder"),
    ("ca", "Builder"),
    ("fr", "Builder"),
    ("pt", "Builder"),
    ("de", "Builder"),
    ("it", "Builder"),
    ("zh", "构建器"),
    ("ja", "ビルダー"),
    ("ko", "빌더"),
    ("ar", "البناء"),
    ("uk", "Збирач"),
    ("ru", "Сборщик"),
    ("hi", "बिल्डर"),
];

const TITLE_VIEWER: Titles = [
    ("en", "Assets"),
    ("es", "Assets"),
    ("ca", "Assets"),
    ("fr", "Assets"),
    ("pt", "Assets"),
    ("de", "Assets"),
    ("it", "Asset"),
    ("zh", "资产"),
    ("ja", "アセット"),
    ("ko", "에셋"),
    ("ar", "الأصول"),
    ("uk", "Ассети"),
    ("ru", "Ассеты"),
    ("hi", "एसेट्स"),
];

const TITLE_TASK_PLAN: Titles = [
    ("en", "Tasks"),
    ("es", "Tareas"),
    ("ca", "Tasques"),
    ("fr", "Tâches"),
    ("pt", "Tarefas"),
    ("de", "Aufgaben"),
    ("it", "Attività"),
    ("zh", "任务"),
    ("ja", "タスク"),
    ("ko", "작업"),
    ("ar", "المهام"),
    ("uk", "Завдання"),
    ("ru", "Задачи"),
    ("hi", "कार्य"),
];

const TITLE_TASK_DELEGATIONS: Titles = [
    ("en", "Specialist"),
    ("es", "Especialista"),
    ("ca", "Especialista"),
    ("fr", "Spécialiste"),
    ("pt", "Especialista"),
    ("de", "Spezialist"),
    ("it", "Specialista"),
    ("zh", "专家"),
    ("ja", "スペシャリスト"),
    ("ko", "전문가"),
    ("ar", "المتخصص"),
    ("uk", "Спеціаліст"),
    ("ru", "Специалист"),
    ("hi", "विशेषज्ञ"),
];

// Approved exception: no legacy "Calidad" key exists; the texts are the views'
// `ux.rebuild.metrics` in all fourteen languages.
const TITLE_TASK_QUALITY: Titles = [
    ("en", "Metrics"),
    ("es", "Métricas"),
    ("ca", "Mètriques"),
    ("fr", "Métriques"),
    ("pt", "Métricas"),
    ("de", "Metriken"),
    ("it", "Metriche"),
    ("zh", "指标"),
    ("ja", "メトリクス"),
    ("ko", "지표"),
    ("ar", "المقاييس"),
    ("uk", "Метрики"),
    ("ru", "Метрики"),
    ("hi", "मेट्रिक्स"),
];

const TITLE_TASK_RECAP: Titles = [
    ("en", "Recap"),
    ("es", "Resumen"),
    ("ca", "Recap"),
    ("fr", "Recap"),
    ("pt", "Recap"),
    ("de", "Recap"),
    ("it", "Recap"),
    ("zh", "Recap"),
    ("ja", "Recap"),
    ("ko", "Recap"),
    ("ar", "Recap"),
    ("uk", "Recap"),
    ("ru", "Recap"),
    ("hi", "Recap"),
];

const TITLE_TASK_LOG: Titles = [
    ("en", "Log"),
    ("es", "Registro"),
    ("ca", "Registre"),
    ("fr", "Journal"),
    ("pt", "Log"),
    ("de", "Protokoll"),
    ("it", "Registro"),
    ("zh", "日志"),
    ("ja", "ログ"),
    ("ko", "로그"),
    ("ar", "السجل"),
    ("uk", "Журнал"),
    ("ru", "Журнал"),
    ("hi", "लॉग"),
];

const TITLE_USAGE: Titles = [
    ("en", "Usage"),
    ("es", "Uso"),
    ("ca", "Ús"),
    ("fr", "Usage"),
    ("pt", "Uso"),
    ("de", "Nutzung"),
    ("it", "Utilizzo"),
    ("zh", "用量"),
    ("ja", "使用量"),
    ("ko", "사용량"),
    ("ar", "الاستخدام"),
    ("uk", "Використання"),
    ("ru", "Расход"),
    ("hi", "उपयोग"),
];

const TITLE_SYSTEM: Titles = [
    ("en", "Computer Stats"),
    ("es", "Estadísticas del equipo"),
    ("ca", "Recursos del sistema"),
    ("fr", "Ressources système"),
    ("pt", "Estatísticas do computador"),
    ("de", "Systemressourcen"),
    ("it", "Risorse del computer"),
    ("zh", "系统资源"),
    ("ja", "システム統計"),
    ("ko", "컴퓨터 통계"),
    ("ar", "إحصاءات الحاسوب"),
    ("uk", "Ресурси системи"),
    ("ru", "Системные ресурсы"),
    ("hi", "कंप्यूटर आँकड़े"),
];

fn builtin(
    id: &'static str,
    title: &'static Titles,
    icon: &'static str,
    tone: PanelTone,
    order: i32,
) -> PanelDef {
    PanelDef {
        id: id.to_owned(),
        source: PanelSource::Builtin,
        title: PanelTitle::Localized(title),
        icon: PanelIcon::Lucide(icon),
        tone,
        order,
    }
}

/// The mark a plugin's manifest names (`PANEL_ICONS` in `src/shared/plugins.ts`), as the legacy
/// rail maps it. An unknown name is the plug, as the manifest's default is.
pub fn plugin_lucide(name: &str) -> &'static str {
    match name {
        "shield" => "shield-alert",
        "bug" => "bug",
        "globe" => "globe",
        "file" => "file",
        "key" => "key-round",
        "code" => "code",
        "target" => "target",
        "fingerprint" => "fingerprint",
        "flask" => "flask-conical",
        "brain" => "brain",
        "activity" => "activity",
        "scroll" => "scroll-text",
        "monitor" => "monitor-play",
        _ => "plug",
    }
}

/// Every icon the dock draws: the built-in marks plus the names a plugin may choose.
pub const DOCK_ICONS: [&str; 25] = [
    "sticky-note",
    "folder-tree",
    "wand-sparkles",
    "hammer",
    "boxes",
    "images",
    "list-todo",
    "users",
    "sparkles",
    "scroll-text",
    "wallet",
    "activity",
    "plug",
    "shield-alert",
    "bug",
    "file",
    "key-round",
    "code",
    "target",
    "fingerprint",
    "flask-conical",
    "brain",
    "monitor-play",
    "ellipsis",
    "pin",
];

/// The dock's registry, in rail order: the built-ins, then every enabled plugin that
/// declares a panel (`plugin:<token>`, order 200 upwards in the order the store lists them).
pub fn registry(plugins: &[Summary]) -> Vec<PanelDef> {
    let mut panels = vec![
        builtin("browser", &TITLE_BROWSER, "globe", PanelTone::Primary, 10),
        builtin(
            "terminal",
            &TITLE_TERMINAL,
            "square-terminal",
            PanelTone::Success,
            20,
        ),
        builtin("notes", &TITLE_NOTES, "sticky-note", PanelTone::Warning, 30),
        builtin("work", &TITLE_WORK, "folder-tree", PanelTone::Warning, 40),
        builtin("errands", &TITLE_ERRANDS, "list-todo", PanelTone::Primary, 45),
        builtin(
            "generate",
            &TITLE_GENERATE,
            "wand-sparkles",
            PanelTone::Violet,
            50,
        ),
        builtin("render", &TITLE_RENDER, "monitor-play", PanelTone::Violet, 52),
        builtin("game", &TITLE_GAME, "target", PanelTone::Violet, 53),
        builtin("sculta", &TITLE_SCULTA, "boxes", PanelTone::Violet, 54),
        builtin("builder", &TITLE_BUILDER, "hammer", PanelTone::Violet, 55),
        builtin("viewer", &TITLE_VIEWER, "images", PanelTone::Primary, 60),
        builtin(
            "task-plan",
            &TITLE_TASK_PLAN,
            "list-todo",
            PanelTone::Primary,
            70,
        ),
        builtin(
            "task-delegations",
            &TITLE_TASK_DELEGATIONS,
            "users",
            PanelTone::Violet,
            80,
        ),
        builtin(
            "task-quality",
            &TITLE_TASK_QUALITY,
            "gauge",
            PanelTone::Primary,
            85,
        ),
        builtin(
            "task-recap",
            &TITLE_TASK_RECAP,
            "sparkles",
            PanelTone::Success,
            90,
        ),
        builtin(
            "task-log",
            &TITLE_TASK_LOG,
            "scroll-text",
            PanelTone::Warning,
            100,
        ),
        builtin("usage", &TITLE_USAGE, "wallet", PanelTone::Success, 110),
        builtin("system", &TITLE_SYSTEM, "activity", PanelTone::Primary, 120),
        builtin("needs-you", &TITLE_NEEDS_YOU, "shield-alert", PanelTone::Warning, 130),
    ];
    let mut order = 200;
    for plugin in plugins.iter().filter(|plugin| plugin.enabled) {
        let Some(panel) = &plugin.panel else { continue };
        let lucide = plugin_lucide(&panel.icon);
        let icon = match &panel.icon_file {
            Some(path) => PanelIcon::File {
                path: path.clone(),
                fallback: lucide,
            },
            None => PanelIcon::Lucide(lucide),
        };
        panels.push(PanelDef {
            id: format!("{PLUGIN_PREFIX}{}", plugin.id),
            source: PanelSource::Plugin(plugin.id.clone()),
            title: PanelTitle::Own(panel.title.clone()),
            icon,
            tone: PanelTone::parse(&panel.tone).unwrap_or(PanelTone::Violet),
            order,
        });
        order += 1;
    }
    rail_order(&mut panels);
    panels
}

/// The rail's order: the panel's `order`, and the id when two share it. The id tie-break keeps the
/// rail stable across a registry rebuild (the legacy read the plugin list in store order, which an
/// install may append to).
fn rail_order(panels: &mut [PanelDef]) {
    panels.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.id.cmp(&b.id)));
}

/// The rail's default order while `PanelState::order` is empty: the core panels in registry
/// order. It is computed in memory and never written until the person drags a glyph and patches
/// `order`.
pub fn default_rail_order(panels: &[PanelDef]) -> Vec<String> {
    panels
        .iter()
        .filter(|panel| DEFAULT_PINNED_IDS.contains(&panel.id.as_str()))
        .map(|panel| panel.id.clone())
        .collect()
}

/// The most bytes read for one plugin icon file. The legacy inlined the whole image into a data
/// URL; a rail mark that big is not a mark, so an oversized file is refused instead of read.
pub const MAX_ICON_BYTES: u64 = 512 * 1024;

/// A plugin's own rail mark, read once from its installed folder: the manifest's `iconFile`, which
/// validates as a relative `.svg` or `.png` inside the plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PanelImage {
    Svg(Vec<u8>),
    Png(Vec<u8>),
}

/// Reads a plugin's `iconFile` from `<data_dir>/plugins/<id>`, contained and bounded. `None` for a
/// missing, escaped, oversized, empty or non-image file: the rail then draws the manifest's named
/// mark (the legacy `iconUrl` did the same, with no data URL).
pub fn plugin_icon(data_dir: &Path, plugin_id: &str, path: &str) -> Option<PanelImage> {
    let lower = path.to_ascii_lowercase();
    let svg = lower.ends_with(".svg");
    if !svg && !lower.ends_with(".png") {
        return None;
    }
    // The folder is derived from the id, never from a stored path, as the store does.
    let id = ada_domain::PluginId::new(plugin_id).ok()?;
    let folder = data_dir.join(crate::plugins::DIR).join(id.as_str());
    let bytes = icon_file(&folder, path)?;
    Some(if svg {
        PanelImage::Svg(bytes)
    } else {
        PanelImage::Png(bytes)
    })
}

/// One image file inside an installed plugin folder, canonicalized so a symlink cannot leave it.
fn icon_file(folder: &Path, path: &str) -> Option<Vec<u8>> {
    let folder = folder.canonicalize().ok()?;
    let resolved = folder.join(path).canonicalize().ok()?;
    if !resolved.starts_with(&folder) {
        return None;
    }
    // `canonicalize` already followed a symlink; the file that is read is the one inside.
    let metadata = fs::metadata(&resolved).ok()?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > MAX_ICON_BYTES {
        return None;
    }
    fs::read(&resolved).ok()
}

/// The state after the registry changed: an `active` or pinned id whose panel no longer exists (its
/// plugin was disabled, removed or lost its panel) is dropped, and a dock whose panel is gone closes.
/// Built-in ids always survive; only `plugin:<token>` can vanish, and no ghost id is left behind.
pub fn repaired(state: &PanelState, panels: &[PanelDef]) -> PanelState {
    let known = |id: &str| panels.iter().any(|panel| panel.id == id);
    PanelState {
        active: state.active.clone().filter(|id| known(id)),
        width: state.width,
        pinned: state
            .pinned
            .iter()
            .filter(|id| known(id))
            .cloned()
            .collect(),
        order: state
            .order
            .iter()
            .filter(|id| known(id))
            .cloned()
            .collect(),
        rail_version: state.rail_version,
    }
}

/// Why a panel request did not run. `Display` is the text the views show.
#[derive(Debug, thiserror::Error)]
pub enum PanelError {
    #[error("{0}")]
    Rejected(String),
    #[error("invalid request: {0}")]
    Malformed(String),
    #[error("{context}: {source}")]
    Io {
        context: String,
        source: std::io::Error,
    },
    #[error(transparent)]
    Store(#[from] ada_store::StoreError),
}

impl PanelError {
    pub(crate) fn rejected(message: impl Into<String>) -> Self {
        Self::Rejected(message.into())
    }

    pub(crate) fn io(context: impl Into<String>, source: std::io::Error) -> Self {
        Self::Io {
            context: context.into(),
            source,
        }
    }
}

/// An id the dock may keep: a built-in panel, or a plugin's `plugin:<token>`.
pub fn is_panel_id(id: &str) -> bool {
    if BUILTIN_IDS.contains(&id) {
        return true;
    }
    id.strip_prefix(PLUGIN_PREFIX).is_some_and(|token| {
        !token.is_empty()
            && token.len() <= 64
            && token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    })
}

/// The legacy `PanelState`. `active` is `None` while the dock is collapsed to its rail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PanelState {
    pub active: Option<String>,
    pub width: u16,
    /// Panels the person pinned: the rail keeps them first and the toggle reopens the first one.
    /// A pin no longer implies a mounted body: the native dock never keeps a hidden panel alive.
    pub pinned: Vec<String>,
    /// Custom rail mark order (built-in and pinned/active panels), omitted when default.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub order: Vec<String>,
    /// Version of the rail pin defaults; older documents without it are migrated once.
    #[serde(rename = "railVersion")]
    pub rail_version: u32,
}

impl Default for PanelState {
    fn default() -> Self {
        Self {
            active: None,
            width: DEFAULT_WIDTH,
            pinned: DEFAULT_PINNED_IDS
                .iter()
                .map(|id| (*id).to_owned())
                .collect(),
            order: Vec::new(),
            rail_version: RAIL_VERSION,
        }
    }
}

fn repair_panel_ids(stored: &Value, key: &str) -> Vec<String> {
    let mut ids = Vec::new();
    for id in stored
        .get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if is_panel_id(id) && !ids.iter().any(|seen| seen == id) {
            ids.push(id.to_owned());
        }
    }
    ids
}

fn validate_panel_ids(
    ids: &[String],
    duplicate_message: impl Fn(&str) -> String,
) -> Result<(), PanelError> {
    for (index, id) in ids.iter().enumerate() {
        if !is_panel_id(id) {
            return Err(PanelError::rejected(format!("unknown panel {id:?}")));
        }
        if ids[..index].contains(id) {
            return Err(PanelError::rejected(duplicate_message(id)));
        }
    }
    Ok(())
}

impl PanelState {
    /// Reads the stored document. A missing or unreadable one is the default; stored values that
    /// are no longer valid (the legacy app had more panel ids, and a wider range) are repaired
    /// rather than refused, so an old database never blocks the dock.
    pub fn load(store: &Store) -> Result<Self, PanelError> {
        Ok(Self::stored(store)?.unwrap_or_default())
    }

    /// The stored document, repaired; `None` while nothing was ever stored (a fresh install).
    pub fn stored(store: &Store) -> Result<Option<Self>, PanelError> {
        let Some(text) = store.settings().get(STATE_KEY)? else {
            return Ok(None);
        };
        Ok(Some(Self::repair(
            &serde_json::from_str(&text).unwrap_or(Value::Null),
        )))
    }

    fn repair(stored: &Value) -> Self {
        let width = stored
            .get("width")
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite())
            .map_or(DEFAULT_WIDTH, |n| {
                n.round().clamp(f64::from(MIN_WIDTH), f64::from(MAX_WIDTH)) as u16
            });
        let active = stored
            .get("active")
            .and_then(Value::as_str)
            .filter(|id| is_panel_id(id))
            .map(str::to_owned);
        let stored_pinned = repair_panel_ids(stored, "pinned");
        let order = repair_panel_ids(stored, "order");
        let version = stored
            .get("railVersion")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let append_missing = |pinned: &mut Vec<String>, ids: &[&str]| {
            for id in ids {
                if is_panel_id(id) && !pinned.iter().any(|seen| seen == id) {
                    pinned.push((*id).to_owned());
                }
            }
        };
        let (pinned, rail_version) = if version < 2 {
            // Documents without a rail version (0) or from version 1 get the eleven default pins
            // once, keeping whatever the person had pinned without duplicates.
            let mut pinned: Vec<String> = DEFAULT_PINNED_IDS
                .iter()
                .filter(|id| is_panel_id(id))
                .map(|id| (*id).to_owned())
                .collect();
            for id in stored_pinned {
                if !pinned.contains(&id) {
                    pinned.push(id);
                }
            }
            (pinned, RAIL_VERSION)
        } else if version == 2 {
            // Version 2 predates `task-plan`, `usage` and `system` and the new four; they are added
            // once in registry order when absent, keeping the stored order and any unpins.
            let mut pinned = stored_pinned;
            append_missing(&mut pinned, &["task-plan", "usage", "system"]);
            append_missing(&mut pinned, &NEW_DEFAULT_IDS);
            (pinned, RAIL_VERSION)
        } else if version == 3 {
            // Version 3 predates `task-plan` and the new four; they are appended once only when
            // absent, so an existing pin keeps its position and every stored unpin is untouched.
            let mut pinned = stored_pinned;
            append_missing(&mut pinned, &["task-plan"]);
            append_missing(&mut pinned, &NEW_DEFAULT_IDS);
            (pinned, RAIL_VERSION)
        } else if version == 4 {
            // Version 4 keeps its pinned verbatim and gains the four panels it could not know.
            let mut pinned = stored_pinned;
            append_missing(&mut pinned, &NEW_DEFAULT_IDS);
            (pinned, RAIL_VERSION)
        } else {
            // Version 5 and later are respected verbatim, including an empty `pinned` or one
            // without any default.
            (
                stored_pinned,
                u32::try_from(version).unwrap_or(RAIL_VERSION),
            )
        };
        Self {
            active,
            width,
            pinned,
            order,
            rail_version,
        }
    }

    /// Applies a patch, validating every field it names; nothing changes unless all are valid.
    pub fn patched(&self, patch: &PanelPatch) -> Result<Self, PanelError> {
        let mut next = self.clone();
        if let Some(active) = &patch.active {
            if let Some(id) = active
                && !is_panel_id(id)
            {
                return Err(PanelError::rejected(format!("unknown panel {id:?}")));
            }
            next.active = active.clone();
        }
        if let Some(width) = patch.width {
            if !(MIN_WIDTH..=MAX_WIDTH).contains(&width) {
                return Err(PanelError::rejected(format!(
                    "the panel width must be between {MIN_WIDTH} and {MAX_WIDTH}"
                )));
            }
            next.width = width;
        }
        if let Some(pinned) = &patch.pinned {
            validate_panel_ids(pinned, |id| format!("panel {id:?} is pinned twice"))?;
            next.pinned = pinned.clone();
        }
        if let Some(order) = &patch.order {
            validate_panel_ids(order, |id| format!("panel {id:?} is ordered twice"))?;
            next.order = order.clone();
        }
        Ok(next)
    }

    /// Writes the document through the settings repository, in the legacy shape.
    pub fn save(&self, store: &Store, now_ms: i64) -> Result<(), PanelError> {
        store
            .settings()
            .set(STATE_KEY, &json!(self).to_string(), now_ms)?;
        Ok(())
    }
}

/// `active` is a double option: absent leaves it, `null` collapses the dock, a string opens one.
fn present<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(d).map(Some)
}

/// The `ada.panel.state` post. Every field is optional, so the views can send a whole state or
/// one change; unknown fields are refused.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PanelPatch {
    #[serde(default, deserialize_with = "present")]
    pub active: Option<Option<String>>,
    #[serde(default)]
    pub width: Option<u16>,
    #[serde(default)]
    pub pinned: Option<Vec<String>>,
    #[serde(default)]
    pub order: Option<Vec<String>>,
    #[serde(default, rename = "leftWidth")]
    pub left_width: Option<u16>,
    #[serde(default, rename = "leftCollapsed")]
    pub left_collapsed: Option<bool>,
}

/// Runs one `ada.panel.state` post: validates, stores and returns the state the views keep.
pub fn set_state(data: &mut AppData, value: Value, now_ms: i64) -> Result<PanelState, PanelError> {
    let patch: PanelPatch =
        serde_json::from_value(value).map_err(|error| PanelError::Malformed(error.to_string()))?;
    let next = data.panel.patched(&patch)?;
    let mut layout = data.layout.clone();
    if let Some(width) = patch.left_width {
        if !(LEFT_MIN_WIDTH..=LEFT_MAX_WIDTH).contains(&width) {
            return Err(PanelError::rejected(format!(
                "the sidebar width must be between {LEFT_MIN_WIDTH} and {LEFT_MAX_WIDTH}"
            )));
        }
        layout.left_width = width;
    }
    if let Some(collapsed) = patch.left_collapsed {
        layout.left_collapsed = collapsed;
    }
    let store = data.store.as_ref().ok_or_else(|| {
        PanelError::rejected("the database is unavailable, so nothing can be saved")
    })?;
    // A layout-only patch leaves `panel.state` untouched in the database.
    let layout_patch = patch.left_width.is_some() || patch.left_collapsed.is_some();
    if layout_patch {
        layout.save(store, now_ms)?;
    }
    if !layout_patch || next != data.panel {
        next.save(store, now_ms)?;
        data.panel_stored = true;
    }
    data.layout = layout;
    data.panel = next.clone();
    Ok(next)
}

/// The width after a `Ctrl+Alt+Left/Right` press, kept inside the stored range. `None` when the
/// width is already at that end: there is nothing to store, and the rail must not churn the
/// database for a press that changes nothing.
pub fn nudged(width: u16, steps: i32) -> Option<u16> {
    let current = width.clamp(MIN_WIDTH, MAX_WIDTH);
    let next = i32::from(current) + steps * i32::from(STEP);
    let next = next.clamp(i32::from(MIN_WIDTH), i32::from(MAX_WIDTH)) as u16;
    (next != current).then_some(next)
}

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

/// The host event answering a panel post: its name and its data.
pub fn answer(data: &mut AppData, action: &str, value: Value) -> (&'static str, Value) {
    match action {
        STATE => match set_state(data, value, now_ms()) {
            Ok(state) => (
                STATE,
                json!({ "ok": true, "state": state, "layout": data.layout }),
            ),
            Err(error) => (
                STATE,
                json!({ "ok": false, "error": error.to_string(), "state": data.panel, "layout": data.layout }),
            ),
        },
        NOTES => (REPLY, reply("notes", &value, notes_op(data, &value))),
        WORK => (REPLY, reply("work", &value, work_op(data, &value))),
        other => (
            REPLY,
            json!({ "ok": false, "area": "", "error": format!("unknown request {other}") }),
        ),
    }
}

fn reply(area: &str, request: &Value, result: Result<Value, PanelError>) -> Value {
    let rid = request.get("rid").cloned().unwrap_or(Value::Null);
    let op = request.get("op").cloned().unwrap_or(Value::Null);
    match result {
        Ok(payload) => json!({ "rid": rid, "area": area, "op": op, "ok": true, "data": payload }),
        Err(error) => {
            json!({ "rid": rid, "area": area, "op": op, "ok": false, "error": error.to_string() })
        }
    }
}

fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str, PanelError> {
    value
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| PanelError::Malformed(format!("{key} is missing")))
}

fn notes_op(data: &AppData, value: &Value) -> Result<Value, PanelError> {
    let scope = text(value, "scope")?;
    if scope != notes::GLOBAL && !data.projects.iter().any(|p| p.id.as_str() == scope) {
        return Err(PanelError::rejected("unknown project for these notes"));
    }
    let root = data.data_dir.join(notes::DIR);
    match text(value, "op")? {
        "list" => Ok(json!(notes::list(&root, scope)?)),
        "read" => Ok(
            json!({ "name": text(value, "name")?, "text": notes::read(&root, scope, text(value, "name")?)? }),
        ),
        "write" => Ok(json!(notes::write(
            &root,
            scope,
            text(value, "name")?,
            text(value, "content")?
        )?)),
        "remove" => {
            notes::remove(&root, scope, text(value, "name")?)?;
            Ok(Value::Null)
        }
        other => Err(PanelError::Malformed(format!("unknown notes op {other:?}"))),
    }
}

fn work_op(data: &AppData, value: &Value) -> Result<Value, PanelError> {
    let project = text(value, "projectId")?;
    let folder = data
        .projects
        .iter()
        .find(|p| p.id.as_str() == project)
        .map(|p| p.folder.as_str())
        .ok_or_else(|| PanelError::rejected("unknown project"))?;
    let root = work::Root::open(Path::new(folder))?;
    let path = value.get("path").and_then(Value::as_str).unwrap_or("");
    match text(value, "op")? {
        "list" => Ok(json!(root.list(path)?)),
        "read" => Ok(json!(root.read(path)?)),
        "mkdir" => {
            root.create_folder(path, text(value, "name")?)?;
            Ok(Value::Null)
        }
        "rename" => {
            root.rename(path, text(value, "name")?)?;
            Ok(Value::Null)
        }
        "confirmRemove" => {
            root.validate_remove(path)?;
            let token = uuid::Uuid::new_v4().to_string();
            let mut grants = delete_grants().lock().unwrap_or_else(|e| e.into_inner());
            grants.retain(|_, (_, _, at)| at.elapsed() < Duration::from_secs(60));
            grants.insert(token.clone(), (folder.into(), path.into(), Instant::now()));
            Ok(json!({"token": token}))
        }
        "remove" => {
            let confirmed = value.get("confirm").and_then(Value::as_bool) == Some(true);
            let token = value.get("token").and_then(Value::as_str).unwrap_or("");
            let grant = delete_grants()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(token);
            if !confirmed
                || !grant.is_some_and(|(f, p, at)| {
                    f == folder && p == path && at.elapsed() < Duration::from_secs(60)
                })
            {
                return Err(PanelError::rejected("host confirmation token required"));
            }
            root.remove(path, confirmed)?;
            Ok(Value::Null)
        }
        other => Err(PanelError::Malformed(format!("unknown work op {other:?}"))),
    }
}

