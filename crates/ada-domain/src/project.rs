use serde::{Deserialize, Serialize};

use crate::ValidationError;
use crate::choice::{
    OrchestratorChoice, OrchestratorEffort, ProjectAnalysis, SpecialistChoice, SpecialistEffort,
    SpecialistRuntime,
};
use crate::id::{ProjectId, ProviderId};
use crate::str_enum::str_enum;
use crate::text::{check_len, check_time, is_blank, is_http_url, require_text};

str_enum!(Goal, "goal", {
    Understand => "understand",
    Compare => "compare",
    Extract => "extract",
    Reimplement => "reimplement",
    Create => "create",
    Recomp => "recomp",
    Port => "port",
    Integrate => "integrate",
    Debug => "debug",
    Unlock => "unlock",
    Malware => "malware",
    Security => "security",
});

str_enum!(#[derive(Default)] TargetKind, "target_kind", {
    #[default]
    None => "none",
    Android => "android",
    Elf => "elf",
    Pe => "pe",
    Macho => "macho",
    Dotnet => "dotnet",
    Electron => "electron",
    Javascript => "javascript",
    Archive => "archive",
    Firmware => "firmware",
    Console => "console",
    Folder => "folder",
    File => "file",
    Url => "url",
});

str_enum!(MachineFamily, "project.machine_family", {
    Nes => "nes",
    Snes => "snes",
    Genesis => "genesis",
    Gb => "gb",
    Gba => "gba",
    N64 => "n64",
    NeoGeo => "neogeo",
    Cps1 => "cps1",
    Cps2 => "cps2",
    System16 => "system16",
    Arcade => "arcade",
    M68000 => "m68000",
    X86 => "x86",
    Arm => "arm",
    Dotnet => "dotnet",
});

str_enum!(#[derive(Default)] ProjectKind, "project.kind", {
    #[default]
    Legacy => "",
    Web => "web",
    Desktop => "desktop",
    Game2d => "game2d",
    Api => "api",
    Video => "video",
    Reverse => "reverse",
});

impl ProjectKind {
    pub const fn is_app(self) -> bool {
        !matches!(self, Self::Legacy | Self::Reverse)
    }
}

pub fn optional_target_kind<'de, D: serde::Deserializer<'de>>(de: D) -> Result<TargetKind, D::Error> {
    match Option::<String>::deserialize(de)?.as_deref() {
        None | Some("") => Ok(TargetKind::None),
        Some(kind) => TargetKind::parse(kind).map_err(serde::de::Error::custom),
    }
}

fn default_specialist_rotate() -> bool {
    true
}

/// Suggested project glyphs (the 41 Lucide names previously offered). Any safe Lucide name
/// matching `[A-Za-z][A-Za-z0-9]{0,39}` is also accepted as `glyph:<Name>`; the views validate
/// the name against their `ICONS` catalog.
pub const PROJECT_GLYPHS: &[&str] = &[
    "Folder",
    "FolderKanban",
    "Rocket",
    "Wrench",
    "Palette",
    "Bot",
    "Gamepad2",
    "Globe",
    "Camera",
    "Music",
    "BookOpen",
    "Briefcase",
    "FlaskConical",
    "Code",
    "Sparkles",
    "Star",
    "Heart",
    "Zap",
    "Box",
    "PenTool",
    "Layers",
    "Database",
    "Cloud",
    "Shield",
    "Cpu",
    "Terminal",
    "Image",
    "Video",
    "Mic",
    "Map",
    "Compass",
    "Coffee",
    "Gift",
    "Trophy",
    "Anchor",
    "Feather",
    "Leaf",
    "Sun",
    "Moon",
    "Flame",
    "Snowflake",
];

/// Tint colors a project identity accepts (`""` is the neutral default).
pub const PROJECT_COLORS: &[&str] = &[
    "red", "orange", "amber", "yellow", "lime", "green", "emerald", "teal", "cyan", "sky",
    "blue", "indigo", "violet", "purple", "fuchsia", "pink", "rose", "slate",
];

/// Longest emoji payload (`emoji:<...>`, counted in Unicode scalar values) accepted as an icon.
pub const PROJECT_EMOJI_MAX_CHARS: usize = 16;

/// A safe Lucide glyph name: `[A-Za-z][A-Za-z0-9]{0,39}` (ASCII letters/digits only, at most 40
/// characters).
pub fn is_safe_glyph_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > 40 || !bytes[0].is_ascii_alphabetic() {
        return false;
    }
    bytes[1..].iter().all(|byte| byte.is_ascii_alphanumeric())
}

/// `""` is the default `Folder` glyph; `glyph:<Name>` must be a safe Lucide name
/// (`[A-Za-z][A-Za-z0-9]{0,39}`, no spaces, `/`, `:` or `..`); `emoji:<text>` must carry
/// 1..=16 characters with no whitespace or control characters (ZWJ and VS16 are fine).
pub fn validate_project_icon(icon: &str) -> Result<(), ValidationError> {
    if icon.is_empty() {
        return Ok(());
    }
    if let Some(name) = icon.strip_prefix("glyph:") {
        if is_safe_glyph_name(name) {
            return Ok(());
        }
        return Err(ValidationError::UnknownValue {
            field: "project.icon",
            value: icon.to_owned(),
        });
    }
    if let Some(emoji) = icon.strip_prefix("emoji:") {
        let len = emoji.chars().count();
        if len == 0
            || len > PROJECT_EMOJI_MAX_CHARS
            || emoji.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return Err(ValidationError::FieldFormat {
                field: "project.icon",
                rule: "emoji must be 1..=16 characters without whitespace or control characters",
            });
        }
        return Ok(());
    }
    Err(ValidationError::UnknownValue {
        field: "project.icon",
        value: icon.to_owned(),
    })
}

/// `""` is the neutral default; any other value must be one of [`PROJECT_COLORS`].
pub fn validate_project_color(color: &str) -> Result<(), ValidationError> {
    if color.is_empty() || PROJECT_COLORS.contains(&color) {
        return Ok(());
    }
    Err(ValidationError::UnknownValue {
        field: "project.color",
        value: color.to_owned(),
    })
}

/// A project record. Field names follow the legacy `ProjectRow`.
///
/// `model`, `source_root` and `target_path` may be empty: older and URL rows
/// store them that way. An empty `analysis` column is [`None`], not an empty
/// report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Project {
    pub id: ProjectId,
    pub name: String,
    pub goal: Goal,
    #[serde(default)]
    pub kind: ProjectKind,
    #[serde(default)]
    pub brief: String,
    #[serde(default)]
    pub target_path: String,
    #[serde(default, deserialize_with = "optional_target_kind")]
    pub target_kind: TargetKind,
    #[serde(default)]
    pub machine_family: Option<MachineFamily>,
    pub source_root: String,
    pub folder: String,
    pub owns_folder: bool,
    pub provider: ProviderId,
    pub model: String,
    #[serde(default)]
    pub orchestrator_effort: OrchestratorEffort,
    #[serde(default)]
    pub orchestrator_chain: Vec<OrchestratorChoice>,
    #[serde(default)]
    pub orchestrator_rotate: bool,
    #[serde(default)]
    pub specialist_effort: SpecialistEffort,
    #[serde(default)]
    pub specialist_model: String,
    #[serde(default)]
    pub specialist_runtime: SpecialistRuntime,
    #[serde(default)]
    pub specialist_chain: Vec<SpecialistChoice>,
    #[serde(default = "default_specialist_rotate")]
    pub specialist_rotate: bool,
    #[serde(default)]
    pub local_model: String,
    #[serde(default)]
    pub starter_request: String,
    #[serde(default)]
    pub analysis: Option<ProjectAnalysis>,
    /// Legacy `private_use_ack`. Required when `goal` is [`Goal::Unlock`].
    #[serde(default)]
    pub private_use_acknowledged: bool,
    /// Relative sidebar order; `0` by default. New projects take `max + 1`.
    #[serde(default)]
    pub sort_order: i64,
    /// `""` (default `Folder`), `glyph:<Name>` or `emoji:<grapheme>`. See [`validate_project_icon`].
    #[serde(default)]
    pub icon: String,
    /// `""` (neutral) or one of [`PROJECT_COLORS`]. See [`validate_project_color`].
    #[serde(default)]
    pub color: String,
    pub created_at: i64,
    pub updated_at: i64,
}

impl Project {
    pub fn validate(&self) -> Result<(), ValidationError> {
        ProjectId::new(self.id.as_str())?;
        ProviderId::new(self.provider.as_str())?;
        require_text(&self.name, "project.name", 200)?;
        if self.kind.is_app() {
            require_text(&self.brief, "project.brief", 32_768)?;
        } else {
            check_len(&self.brief, "project.brief", 32_768)?;
        }
        check_len(&self.model, "project.model", 200)?;
        require_text(&self.folder, "project.folder", 4_096)?;
        check_len(&self.target_path, "project.target_path", 4_096)?;
        check_len(&self.source_root, "project.source_root", 4_096)?;
        check_len(&self.specialist_model, "project.specialist_model", 200)?;
        check_len(&self.local_model, "project.local_model", 200)?;
        check_len(&self.starter_request, "project.starter_request", 32_768)?;
        validate_project_icon(&self.icon)?;
        validate_project_color(&self.color)?;
        check_time(self.created_at, self.updated_at)?;
        if self.goal == Goal::Unlock && !self.private_use_acknowledged {
            return Err(ValidationError::PrivateUseRequired);
        }
        for choice in &self.orchestrator_chain {
            choice.validate()?;
        }
        for choice in &self.specialist_chain {
            choice.validate()?;
        }
        if let Some(analysis) = &self.analysis {
            analysis.validate()?;
        }
        self.validate_target()
    }

    fn validate_target(&self) -> Result<(), ValidationError> {
        if self.target_kind == TargetKind::Url
            && !is_blank(&self.target_path)
            && !is_http_url(&self.target_path)
        {
            return Err(ValidationError::TargetUrl);
        }
        Ok(())
    }
}

