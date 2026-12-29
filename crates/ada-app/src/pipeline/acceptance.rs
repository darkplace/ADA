//! Observable acceptance contracts, deterministic check results and structured refinement
//! feedback for app pipeline phases.
//!
//! The model of evidence/claims/unknowns and the bounded refinement loop are adapted from
//! Craft Anything v0.6.1 (`crates/ai/src/rebuild/self_check.rs`, `kinds/mod.rs`), dual licensed
//! MIT OR Apache-2.0. No code was copied:
//! this module implements ADA's own shell/builtin checks and its project-local artifact layout.
use std::io::{self, Write};
use std::path::Path;

use ada_domain::{ProjectKind, Project};
use serde::{Deserialize, Serialize};

use crate::render::{PIPELINE_POSTER, PIPELINE_SCENE, PIPELINE_TEASER};

/// Default number of total check rounds (the first attempt plus refinement rounds).
pub const DEFAULT_MAX_ROUNDS: u8 = 4;
pub const MIN_MAX_ROUNDS: u8 = 3;
pub const MAX_MAX_ROUNDS: u8 = 6;
/// Default acceptance threshold: every required check and every claim must pass.
pub const DEFAULT_THRESHOLD: f64 = 1.0;
/// Default unknown policy: open unknowns block `passed`. The explicit escape is
/// `{"allowUnknowns": true}` in `.ada/acceptance.json`.
pub const DEFAULT_ALLOW_UNKNOWNS: bool = false;

/// Optional project-local configuration: `<project>/.ada/acceptance.json`.
pub const CONFIG_RELATIVE: &str = ".ada/acceptance.json";
pub const SELFCHECK_SCRIPT: &str = ".ada-selfcheck.sh";

/// Optional web accessibility claims. Disabled by default so existing green web projects keep
/// their exact acceptance criteria; enabling `.ada/acceptance.json` `webAccessibility` adds
/// independent claims for accessible control names, image `alt` and document `lang`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebAccessibilityConfig {
    pub enabled: bool,
    pub controls_named: bool,
    pub image_alt: bool,
    pub lang: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
}

impl Default for WebAccessibilityConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            controls_named: true,
            image_alt: true,
            lang: true,
            language: None,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WebAccessibilityDocument {
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    controls_named: Option<bool>,
    #[serde(default)]
    image_alt: Option<bool>,
    #[serde(default)]
    lang: Option<bool>,
    #[serde(default)]
    language: Option<String>,
}

impl WebAccessibilityDocument {
    fn resolve(self) -> WebAccessibilityConfig {
        let defaults = WebAccessibilityConfig::default();
        let language = self
            .language
            .map(|value| value.trim().to_lowercase())
            .filter(|value| !value.is_empty());
        WebAccessibilityConfig {
            enabled: self.enabled.unwrap_or(defaults.enabled),
            controls_named: self.controls_named.unwrap_or(defaults.controls_named),
            image_alt: self.image_alt.unwrap_or(defaults.image_alt),
            lang: self.lang.unwrap_or(defaults.lang),
            language,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AcceptanceConfig {
    pub threshold: f64,
    pub max_rounds: u8,
    /// Explicit escape hatch, false by default: when true, open unknowns are still reported
    /// but do not block `passed` if required checks and the threshold are met.
    #[serde(default)]
    pub allow_unknowns: bool,
    /// Optional web accessibility claims; disabled unless declared in `.ada/acceptance.json`.
    #[serde(default)]
    pub web_accessibility: WebAccessibilityConfig,
}

impl Default for AcceptanceConfig {
    fn default() -> Self {
        Self {
            threshold: DEFAULT_THRESHOLD,
            max_rounds: DEFAULT_MAX_ROUNDS,
            allow_unknowns: DEFAULT_ALLOW_UNKNOWNS,
            web_accessibility: WebAccessibilityConfig::default(),
        }
    }
}

impl AcceptanceConfig {
    pub fn load(folder: &Path) -> Self {
        let path = folder.join(CONFIG_RELATIVE);
        let Ok(bytes) = std::fs::read(&path) else {
            return Self::default();
        };
        match serde_json::from_slice::<ConfigDocument>(&bytes) {
            Ok(document) => Self {
                threshold: document
                    .threshold
                    .filter(|threshold| threshold.is_finite())
                    .unwrap_or(DEFAULT_THRESHOLD)
                    .clamp(0.0, 1.0),
                max_rounds: document
                    .max_rounds
                    .unwrap_or(DEFAULT_MAX_ROUNDS)
                    .clamp(MIN_MAX_ROUNDS, MAX_MAX_ROUNDS),
                allow_unknowns: document.allow_unknowns.unwrap_or(DEFAULT_ALLOW_UNKNOWNS),
                web_accessibility: document
                    .web_accessibility
                    .map(WebAccessibilityDocument::resolve)
                    .unwrap_or_default(),
            },
            Err(error) => {
                eprintln!(
                    "ADA: ignoring invalid {}: {error}",
                    path.display()
                );
                Self::default()
            }
        }
    }

    pub fn unknown_policy(&self) -> UnknownPolicy {
        if self.allow_unknowns {
            UnknownPolicy::Allow
        } else {
            UnknownPolicy::Block
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConfigDocument {
    #[serde(default)]
    threshold: Option<f64>,
    #[serde(default)]
    max_rounds: Option<u8>,
    #[serde(default)]
    allow_unknowns: Option<bool>,
    #[serde(default)]
    web_accessibility: Option<WebAccessibilityDocument>,
}

/// Whether open unknowns prevent `passed`. `Block` is the default (Craft Anything v0.7.0
/// `good()` requires `unknowns.is_empty()`); `Allow` is the explicit, documented escape
/// configured with `allowUnknowns: true` in `.ada/acceptance.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnknownPolicy {
    Block,
    Allow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CheckKind {
    Build,
    Tests,
    Smoke,
    RoutesStates,
    SelfTest,
    Outputs,
    Accessibility,
    Language,
}

impl CheckKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Build => "build",
            Self::Tests => "tests",
            Self::Smoke => "smoke",
            Self::RoutesStates => "routes-states",
            Self::SelfTest => "self-test",
            Self::Outputs => "outputs",
            Self::Accessibility => "accessibility",
            Self::Language => "language",
        }
    }

    pub fn parse(token: &str) -> Option<Self> {
        match token.trim().to_ascii_lowercase().replace('_', "-").as_str() {
            "build" => Some(Self::Build),
            "tests" | "test" => Some(Self::Tests),
            "smoke" => Some(Self::Smoke),
            "routes-states" | "routes" | "states" | "routesandstates" => {
                Some(Self::RoutesStates)
            }
            "self-test" | "selftest" => Some(Self::SelfTest),
            "outputs" | "output" => Some(Self::Outputs),
            "accessibility" | "a11y" | "accesibilidad" => Some(Self::Accessibility),
            "language" | "lang" | "idioma" | "locale" => Some(Self::Language),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Criterion {
    pub id: String,
    pub text: String,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum BuiltinCheck {
    Outputs { outputs: Vec<String> },
    ProjectFiles { extensions: Vec<String> },
    RenderAssets { outputs: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckSpec {
    pub id: String,
    pub kind: CheckKind,
    pub title: String,
    pub command: Option<String>,
    pub builtin: Option<BuiltinCheck>,
    pub required: bool,
    pub weight: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Claim {
    pub id: String,
    pub criterion: Option<String>,
    pub kind: CheckKind,
    pub text: String,
    pub passed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Unknown {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub criterion: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<CheckKind>,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

const SKIP_MARKER_PREFIX: &str = "ADA_SKIPPED::";
const SKIP_NO_TESTS_MARKER_PREFIX: &str = "ADA_SKIPPED_NO_TESTS::";

/// A check that was not executed (or had no tests to run). Kept as a serialized field of
/// [`CheckResult`] (`skipped`, `skipReason`, `noTestsRan`) without changing the struct's fields,
/// so every existing `CheckResult { .. }` literal in other modules keeps compiling; the state is
/// carried in `error` behind a private marker and rendered by the custom serializer.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckResult {
    pub id: String,
    pub kind: CheckKind,
    pub title: String,
    pub required: bool,
    pub weight: u32,
    pub passed: bool,
    pub exit_code: Option<i32>,
    pub output: String,
    pub error: Option<String>,
    pub claims: Vec<Claim>,
    pub unknowns: Vec<Unknown>,
}

fn skip_marker(reason: &str, no_tests_ran: bool) -> String {
    let prefix = if no_tests_ran {
        SKIP_NO_TESTS_MARKER_PREFIX
    } else {
        SKIP_MARKER_PREFIX
    };
    format!("{prefix}{reason}")
}

impl CheckResult {
    /// Builds a skipped check: not a failure, not a blind pass, with its explicit reason.
    pub fn skipped(
        id: &str,
        kind: CheckKind,
        title: &str,
        required: bool,
        weight: u32,
        reason: impl Into<String>,
        no_tests_ran: bool,
    ) -> Self {
        let reason = reason.into();
        Self {
            id: id.into(),
            kind,
            title: title.into(),
            required,
            weight,
            passed: false,
            exit_code: None,
            output: String::new(),
            error: Some(skip_marker(&reason, no_tests_ran)),
            claims: Vec::new(),
            unknowns: Vec::new(),
        }
    }

    pub fn is_skipped(&self) -> bool {
        self.skip_reason().is_some()
    }

    pub fn skip_reason(&self) -> Option<&str> {
        let error = self.error.as_deref()?;
        error
            .strip_prefix(SKIP_MARKER_PREFIX)
            .or_else(|| error.strip_prefix(SKIP_NO_TESTS_MARKER_PREFIX))
    }

    pub fn no_tests_ran(&self) -> bool {
        self.error
            .as_deref()
            .is_some_and(|error| error.starts_with(SKIP_NO_TESTS_MARKER_PREFIX))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckResultWire {
    id: String,
    kind: CheckKind,
    title: String,
    required: bool,
    weight: u32,
    passed: bool,
    exit_code: Option<i32>,
    output: String,
    error: Option<String>,
    claims: Vec<Claim>,
    unknowns: Vec<Unknown>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    skipped: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    skip_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    no_tests_ran: Option<bool>,
}

impl Serialize for CheckResult {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let skipped = self.is_skipped();
        CheckResultWire {
            id: self.id.clone(),
            kind: self.kind,
            title: self.title.clone(),
            required: self.required,
            weight: self.weight,
            passed: self.passed,
            exit_code: self.exit_code,
            output: self.output.clone(),
            error: if skipped { None } else { self.error.clone() },
            claims: self.claims.clone(),
            unknowns: self.unknowns.clone(),
            skipped: skipped.then_some(true),
            skip_reason: self.skip_reason().map(str::to_owned),
            no_tests_ran: skipped.then(|| self.no_tests_ran()),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for CheckResult {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = CheckResultWire::deserialize(deserializer)?;
        let skipped = wire.skipped.unwrap_or(false) || wire.skip_reason.is_some();
        let error = if skipped {
            let reason = wire
                .skip_reason
                .or(wire.error)
                .unwrap_or_else(|| "skipped".into());
            Some(skip_marker(&reason, wire.no_tests_ran.unwrap_or(false)))
        } else {
            wire.error
        };
        Ok(Self {
            id: wire.id,
            kind: wire.kind,
            title: wire.title,
            required: wire.required,
            weight: wire.weight,
            passed: wire.passed,
            exit_code: wire.exit_code,
            output: wire.output,
            error,
            claims: wire.claims,
            unknowns: wire.unknowns,
        })
    }
}

/// One skipped check or optional claim reported at report level (including checks that are not
/// a [`CheckResult`], such as a missing test script or disabled optional accessibility claims).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedCheck {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<CheckKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub reason: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub no_tests_ran: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcceptanceContract {
    pub phase: String,
    pub criteria: Vec<Criterion>,
    pub checks: Vec<CheckSpec>,
    pub unknowns: Vec<Unknown>,
    pub threshold: f64,
    pub max_rounds: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcceptanceReport {
    pub run_id: String,
    pub phase: String,
    pub round: u8,
    pub max_rounds: u8,
    pub threshold: f64,
    pub score: f64,
    pub passed: bool,
    pub refinable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    pub artifacts: Vec<String>,
    pub criteria: Vec<Criterion>,
    pub checks: Vec<CheckResult>,
    pub claims: Vec<Claim>,
    pub unknowns: Vec<Unknown>,
    /// Checks/claims explicitly not run (optional or missing inputs), not counted as failures.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<SkippedCheck>,
    /// True when no tests ran (missing `.ada-tests.sh`, a skipped tests check or an `ADA_SKIP`
    /// marker with `noTestsRan=1`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub no_tests_ran: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn kind_token(kind: ProjectKind) -> &'static str {
    match kind {
        ProjectKind::Web => "web",
        ProjectKind::Desktop => "desktop",
        ProjectKind::Game2d => "game2d",
        ProjectKind::Api => "api",
        ProjectKind::Video => "video",
        ProjectKind::Legacy => "legacy",
        ProjectKind::Reverse => "reverse",
    }
}

fn gate_kind(kind: ProjectKind, phase_id: &str) -> CheckKind {
    match (kind, phase_id) {
        (_, "scaffold") => CheckKind::SelfTest,
        (_, "implement") => CheckKind::Build,
        (ProjectKind::Web, "verify") => CheckKind::Smoke,
        (ProjectKind::Api, "verify") => CheckKind::Smoke,
        (ProjectKind::Desktop, "verify") => CheckKind::Build,
        (ProjectKind::Game2d, "verify") => CheckKind::SelfTest,
        (ProjectKind::Video, "verify") => CheckKind::SelfTest,
        (_, "package") => CheckKind::Outputs,
        _ => CheckKind::SelfTest,
    }
}

fn source_extensions(kind: ProjectKind) -> Vec<String> {
    let extensions: &[&str] = match kind {
        ProjectKind::Web => &["html", "htm", "css", "js", "mjs", "ts", "tsx", "json"],
        ProjectKind::Desktop => &[
            "rs", "ts", "tsx", "js", "py", "go", "c", "cpp", "cs", "json", "html",
        ],
        ProjectKind::Api => &["rs", "ts", "js", "py", "go", "java", "json", "yaml", "yml"],
        ProjectKind::Game2d => &["json", "png", "svg", "js", "html"],
        ProjectKind::Video => &["html", "css", "js", "png", "svg", "webp", "json"],
        ProjectKind::Legacy | ProjectKind::Reverse => &["json"],
    };
    extensions.iter().map(|ext| (*ext).into()).collect()
}

fn sanitize_segment(value: &str) -> String {
    let sanitized: String = value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    if sanitized.is_empty() {
        "run".into()
    } else {
        sanitized
    }
}

/// Relative path (inside the project folder) of the per-round acceptance artifact.
pub fn artifact_relative(run_id: &str, phase_id: &str, round: u8) -> String {
    format!(
        ".ada/pipeline/{}/{}/round-{}.json",
        sanitize_segment(run_id),
        sanitize_segment(phase_id),
        round
    )
}

fn heading_keyword(heading: &str) -> bool {
    let lower = heading.to_ascii_lowercase();
    [
        "acceptance",
        "criteria",
        "criterion",
        "aceptaci",
        "criterio",
        "definition of done",
        "requisitos",
        "requirements",
        "checks",
        "done",
    ]
    .iter()
    .any(|keyword| lower.contains(keyword))
}

fn strip_list_marker(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    let without_bullet = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .or_else(|| trimmed.strip_prefix("+ "))?;
    let mut text = without_bullet.trim();
    if let Some(rest) = text.strip_prefix("[ ]") {
        text = rest.trim();
    } else if let Some(rest) = text
        .strip_prefix("[x]")
        .or_else(|| text.strip_prefix("[X]"))
    {
        text = rest.trim();
    }
    (!text.is_empty()).then_some(text)
}

fn numbered_list_item(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    let digits = trimmed.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let rest = trimmed[digits..].strip_prefix('.').or_else(|| trimmed[digits..].strip_prefix(')'))?;
    let text = rest.trim();
    (!text.is_empty()).then_some(text)
}

fn truncate_chars(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

/// Extracts observable acceptance criteria from the acceptance/criteria sections of a markdown
/// file. Checklist items anywhere in the document are also accepted.
pub fn criteria_from_markdown(text: &str, source: &str, prefix: &str, limit: usize) -> Vec<Criterion> {
    let mut criteria = Vec::new();
    let mut in_section = false;
    let mut in_fence = false;
    let collect = |item: &str, criteria: &mut Vec<Criterion>| {
        if criteria.len() >= limit {
            return;
        }
        let cleaned = item
            .trim()
            .trim_start_matches(|c: char| c == '-' || c == '*' || c == '•')
            .trim();
        if cleaned.is_empty() {
            return;
        }
        let id = format!("{prefix}-{}", criteria.len() + 1);
        criteria.push(Criterion {
            id,
            text: truncate_chars(cleaned, 300),
            source: source.into(),
        });
    };
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if trimmed.starts_with('#') {
            let heading = trimmed.trim_start_matches('#').trim();
            in_section = heading_keyword(heading);
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        let checklist = trimmed.starts_with("- [ ]")
            || trimmed.starts_with("- [x]")
            || trimmed.starts_with("- [X]")
            || trimmed.starts_with("* [ ]")
            || trimmed.starts_with("* [x]");
        if let Some(item) = strip_list_marker(line).or_else(|| numbered_list_item(line)) {
            if in_section || checklist {
                collect(item, &mut criteria);
            }
        }
    }
    criteria
}

fn read_project_text(folder: &Path, name: &str) -> Option<String> {
    std::fs::read_to_string(folder.join(name)).ok()
}

fn web_asset_outputs() -> Vec<String> {
    vec![PIPELINE_POSTER.into(), PIPELINE_TEASER.into()]
}

/// Builds the acceptance contract of a phase from `brief.md`/`spec.md`, the project blueprint and
/// the stack-specific deterministic checks.
fn js_escape(value: &str) -> String {
    value.replace('\'', "''")
}

fn windows_path(value: &str) -> String {
    value.replace('/', "\\")
}

/// Native gate commands per detected shell. POSIX shells keep the existing templates; Windows
/// shells get PowerShell/cmd syntax with no POSIX commands; fish gets fish syntax. `None` means no
/// executable shell was detected, so the gate cannot run and must be declared honestly.
pub fn localize_gate(gate: &str, env: &crate::prompt_env::PromptEnvironment) -> Option<String> {
    let plan = env.script_plan();
    if !plan.available {
        return None;
    }
    let shell = plan.shell?;
    let posix = matches!(
        shell,
        crate::runtime_env::ShellKind::Sh
            | crate::runtime_env::ShellKind::Bash
            | crate::runtime_env::ShellKind::Zsh
    );
    let powershell = matches!(
        shell,
        crate::runtime_env::ShellKind::Pwsh | crate::runtime_env::ShellKind::PowerShell
    );
    let cmd = shell == crate::runtime_env::ShellKind::Cmd;

    if gate.starts_with("sh -n .ada-verify") || gate == format!("sh -n {}", plan.verify_name()) {
        return plan.verify_syntax_command();
    }
    if gate == "sh .ada-verify.sh" || gate == format!("sh {}", plan.verify_name()) {
        return Some(plan.verify.command.clone());
    }
    if gate.contains("test -d dist") && gate.contains("find dist") {
        if posix {
            return Some(gate.to_owned());
        }
        if powershell {
            return Some(format!(
                "{} -NoProfile -Command \"if (-not (Test-Path -LiteralPath 'dist' -PathType Container)) {{ exit 1 }}; if (-not (Get-ChildItem -LiteralPath 'dist' -Recurse -File | Select-Object -First 1)) {{ exit 1 }}\"",
                shell.command()
            ));
        }
        if cmd {
            return Some("cmd /C \"if not exist dist exit /b 1 & dir /s /b /a-d dist | findstr . >nul\"".to_owned());
        }
        return Some("test -d dist; and test (count (find dist -type f)) -gt 0".to_owned());
    }
    if gate.contains("dist/render.webm") && gate.contains("ADA_PIPELINE_RENDER") {
        if posix {
            return Some(gate.to_owned());
        }
        if powershell {
            return Some(format!(
                "{} -NoProfile -Command \"if (Test-Path -LiteralPath 'dist/render.webm' -PathType Leaf) {{ exit 0 }}; if (-not (Test-Path -LiteralPath 'render.txt' -PathType Leaf)) {{ exit 1 }}; $lines = Get-Content -LiteralPath 'render.txt'; if ($lines.Count -lt 2 -or $lines[0].Trim() -notmatch '^\\d+$' -or $lines[1].Trim() -notmatch '^\\d+$') {{ exit 1 }}; & $env:ADA_PIPELINE_RENDER 'scene.html' $env:ADA_PIPELINE_SCRATCH '--frames' $lines[0].Trim() '--fps' $lines[1].Trim(); if ($LASTEXITCODE -ne 0) {{ exit $LASTEXITCODE }}; New-Item -ItemType Directory -Force -Path 'dist' | Out-Null; if (Test-Path -LiteralPath 'dist/frames') {{ exit 1 }}; Move-Item -LiteralPath $env:ADA_PIPELINE_SCRATCH -Destination 'dist/frames'; exit 0\"",
                shell.command()
            ));
        }
        if cmd {
            return Some("cmd /C \"if exist dist\\render.webm exit /b 0 & if not exist render.txt exit /b 1 & set /p FRAMES=<render.txt & for /f \"skip=1 delims=\" %%F in (render.txt) do @%ADA_PIPELINE_RENDER% scene.html %ADA_PIPELINE_SCRATCH% --frames %%FRAMES --fps %%F & if errorlevel 1 exit /b 1 & if exist dist\\frames exit /b 1 & move %ADA_PIPELINE_SCRATCH% dist\\frames\"".to_owned());
        }
        return Some("if test -s dist/render.webm; exit 0; end; test -f render.txt; or exit 1; \"$ADA_PIPELINE_RENDER\" scene.html \"$ADA_PIPELINE_SCRATCH\" --frames 1 --fps 30; and not test -e dist/frames; and mkdir -p dist; and mv \"$ADA_PIPELINE_SCRATCH\" dist/frames".to_owned());
    }
    if gate.contains("$ADA_PIPELINE_GAME") && gate.contains("--export") && !gate.contains("dist/ada-game") {
        if posix {
            return Some(gate.to_owned());
        }
        if powershell {
            return Some(format!(
                "{} -NoProfile -Command \"& $env:ADA_PIPELINE_GAME --export $env:ADA_PIPELINE_SCRATCH level.json\"",
                shell.command()
            ));
        }
        if cmd {
            return Some("cmd /C \"%ADA_PIPELINE_GAME% --export %ADA_PIPELINE_SCRATCH% level.json\"".to_owned());
        }
        return Some("$ADA_PIPELINE_GAME --export $ADA_PIPELINE_SCRATCH level.json".to_owned());
    }
    if gate.contains("dist/ada-game") && gate.contains("$ADA_PIPELINE_GAME") {
        if posix {
            return Some(gate.to_owned());
        }
        if powershell {
            return Some(format!(
                "{} -NoProfile -Command \"if (Test-Path -LiteralPath 'dist/ada-game' -PathType Leaf) {{ if (-not (Test-Path -LiteralPath 'dist/level.json' -PathType Leaf)) {{ exit 1 }}; if (-not (Test-Path -LiteralPath 'dist/README.md' -PathType Leaf)) {{ exit 1 }}; exit 0 }}; & $env:ADA_PIPELINE_GAME --export 'dist' 'level.json'\"",
                shell.command()
            ));
        }
        if cmd {
            return Some("cmd /C \"if exist dist\\ada-game (if not exist dist\\level.json exit /b 1 & if not exist dist\\README.md exit /b 1 & exit /b 0) else \"%ADA_PIPELINE_GAME%\" --export dist level.json\"".to_owned());
        }
        return Some("if test -e dist/ada-game; test -x dist/ada-game; and cmp -s level.json dist/level.json; and test -s dist/README.md; else; $ADA_PIPELINE_GAME --export dist level.json; end".to_owned());
    }
    if let Some(target) = gate.strip_prefix("test -s ") {
        let target = target.trim().trim_matches('"');
        if posix {
            return Some(gate.to_owned());
        }
        if powershell {
            return Some(format!(
                "{} -NoProfile -Command \"if (-not (Test-Path -LiteralPath '{}' -PathType Leaf)) {{ exit 1 }}; if ((Get-Item -LiteralPath '{}').Length -le 0) {{ exit 1 }}\"",
                shell.command(),
                js_escape(target),
                js_escape(target)
            ));
        }
        if cmd {
            return Some(format!(
                "cmd /C \"if not exist {} exit /b 1\"",
                windows_path(target)
            ));
        }
        return Some(format!("test -s {}", target));
    }
    if gate.contains("$ADA_PIPELINE_RENDER") {
        if posix {
            return Some(gate.to_owned());
        }
        if powershell {
            return Some(format!(
                "{} -NoProfile -Command \"& $env:ADA_PIPELINE_RENDER 'scene.html' $env:ADA_PIPELINE_SCRATCH --frames 1; if ($LASTEXITCODE -ne 0) {{ exit $LASTEXITCODE }}; if (-not (Test-Path -LiteralPath (Join-Path $env:ADA_PIPELINE_SCRATCH 'frame-0001.png') -PathType Leaf)) {{ exit 1 }}\"",
                shell.command()
            ));
        }
        if cmd {
            return Some("cmd /C \"%ADA_PIPELINE_RENDER% scene.html %ADA_PIPELINE_SCRATCH% --frames 1 && if not exist \"%ADA_PIPELINE_SCRATCH%\\frame-0001.png\" exit /b 1\"".to_owned());
        }
        return Some("\"$ADA_PIPELINE_RENDER\" scene.html \"$ADA_PIPELINE_SCRATCH\" --frames 1; and test -s \"$ADA_PIPELINE_SCRATCH/frame-0001.png\"".to_owned());
    }
    if gate.contains("sh ") {
        if posix {
            return Some(gate.to_owned());
        }
        return Some(gate.replacen("sh ", "", 1));
    }
    Some(gate.to_owned())
}

/// Replaces POSIX script names in blueprint prose with the detected script plan names.
pub fn localize_assignment(text: &str, env: &crate::prompt_env::PromptEnvironment) -> String {
    let plan = env.script_plan();
    text.replace(".ada-verify.sh", plan.verify_name())
        .replace(".ada-tests.sh", plan.tests_name())
        .replace(".ada-selfcheck.sh", plan.selfcheck_name())
}

/// Replaces POSIX script output names with the detected script plan names.
pub fn localize_produces(
    produces: &[String],
    env: &crate::prompt_env::PromptEnvironment,
) -> Vec<String> {
    let plan = env.script_plan();
    produces
        .iter()
        .map(|path| {
            path.replace(".ada-verify.sh", plan.verify_name())
                .replace(".ada-tests.sh", plan.tests_name())
                .replace(".ada-selfcheck.sh", plan.selfcheck_name())
        })
        .collect()
}

pub fn build_contract(
    project: &Project,
    phase_id: &str,
    phase_title: &str,
    phase_output: &str,
    gate: Option<&str>,
    produces: &[String],
    folder: &Path,
    config: &AcceptanceConfig,
) -> AcceptanceContract {
    let env = crate::prompt_env::PromptEnvironment::from_current(folder);
    let plan = env.script_plan();
    let mut criteria = Vec::new();
    let mut checks = Vec::new();
    let mut unknowns = Vec::new();

    criteria.push(Criterion {
        id: format!("blueprint:output:{}", phase_id),
        text: format!("Phase delivers: {phase_output}"),
        source: "blueprint".into(),
    });

    let web_assets = project.kind == ProjectKind::Web && phase_id == "assets";
    let output_paths: Vec<String> = if web_assets {
        produces
            .iter()
            .filter(|path| path.as_str() == PIPELINE_SCENE)
            .cloned()
            .collect()
    } else {
        produces.to_vec()
    };
    if !output_paths.is_empty() {
        for path in &output_paths {
            criteria.push(Criterion {
                id: format!("output:{path}"),
                text: format!("Project output exists: `{path}`"),
                source: "blueprint".into(),
            });
        }
        checks.push(CheckSpec {
            id: "outputs".into(),
            kind: CheckKind::Outputs,
            title: format!("Expected outputs present: {}", output_paths.join(", ")),
            command: None,
            builtin: Some(BuiltinCheck::Outputs {
                outputs: output_paths.clone(),
            }),
            required: true,
            weight: 2,
        });
    }

    if phase_id == "implement" {
        let extensions = source_extensions(project.kind);
        criteria.push(Criterion {
            id: "check:project-files".into(),
            text: format!(
                "Project contains source files for a {} implementation",
                kind_token(project.kind)
            ),
            source: "blueprint".into(),
        });
        checks.push(CheckSpec {
            id: "project-files".into(),
            kind: CheckKind::Build,
            title: "Source files exist in the project".into(),
            command: None,
            builtin: Some(BuiltinCheck::ProjectFiles {
                extensions: extensions.clone(),
            }),
            required: true,
            weight: 2,
        });
    }

    if let Some(gate) = gate {
        let kind = gate_kind(project.kind, phase_id);
        match localize_gate(gate, &env) {
            Some(command) => {
                criteria.push(Criterion {
                    id: format!("gate:{phase_id}"),
                    text: format!("Acceptance command passes: `{command}`"),
                    source: "blueprint".into(),
                });
                checks.push(CheckSpec {
                    id: format!("gate-{phase_id}"),
                    kind,
                    title: format!("{} acceptance command", phase_title),
                    command: Some(command),
                    builtin: None,
                    required: true,
                    weight: 3,
                });
            }
            None => {
                criteria.push(Criterion {
                    id: format!("gate:{phase_id}"),
                    text: format!(
                        "Acceptance command cannot run here: no executable shell was detected for `{gate}`"
                    ),
                    source: "blueprint".into(),
                });
                checks.push(CheckSpec {
                    id: format!("gate-{phase_id}"),
                    kind,
                    title: format!(
                        "{} acceptance command unavailable (no executable shell detected)",
                        phase_title
                    ),
                    command: None,
                    builtin: None,
                    required: true,
                    weight: 3,
                });
                unknowns.push(Unknown {
                    id: format!("gate-unavailable-{phase_id}"),
                    criterion: None,
                    kind: Some(kind),
                    text: format!(
                        "No executable shell was detected, so the phase gate `{gate}` could not run."
                    ),
                    value: Some("no shell detected".into()),
                });
            }
        }
    }

    if web_assets {
        let outputs = web_asset_outputs();
        criteria.push(Criterion {
            id: "check:render-assets".into(),
            text: format!("Pipeline renders {}", outputs.join(", ")),
            source: "blueprint".into(),
        });
        checks.push(CheckSpec {
            id: "render-assets".into(),
            kind: CheckKind::SelfTest,
            title: "Render poster and teaser with the bundled renderer".into(),
            command: None,
            builtin: Some(BuiltinCheck::RenderAssets { outputs }),
            required: true,
            weight: 3,
        });
    }

    if matches!(phase_id, "verify" | "package") {
        let tests_script_name = plan.tests_name().to_owned();
        let tests_script = folder.join(&tests_script_name);
        if tests_script.is_file() {
            criteria.push(Criterion {
                id: "check:tests".into(),
                text: format!("Project tests in `{tests_script_name}` pass"),
                source: "blueprint".into(),
            });
            checks.push(CheckSpec {
                id: "tests".into(),
                kind: CheckKind::Tests,
                title: format!("Run the project test script {tests_script_name}"),
                command: plan.available.then(|| plan.tests.command.clone()),
                builtin: None,
                required: false,
                weight: 1,
            });
        } else if phase_id == "verify" {
            unknowns.push(Unknown {
                id: "tests".into(),
                criterion: None,
                kind: Some(CheckKind::Tests),
                text: format!(
                    "No `{tests_script_name}` in the project; automated tests were not run."
                ),
                value: Some(format!("{tests_script_name} missing")),
            });
        }
    }

    if project.kind == ProjectKind::Web && phase_id == "verify" {
        unknowns.push(Unknown {
            id: "web-interactive-states".into(),
            criterion: None,
            kind: Some(CheckKind::RoutesStates),
            text: "Interactive states were not exercised in a browser; only static files, routes and references were verified.".into(),
            value: Some("no browser available in the gate sandbox".into()),
        });
        unknowns.push(Unknown {
            id: "web-build".into(),
            criterion: None,
            kind: Some(CheckKind::Build),
            text: format!(
                "No separate build command was declared; the web site is checked in place by {}.",
                plan.verify_name()
            ),
            value: Some("static site".into()),
        });
        if config.web_accessibility.enabled {
            criteria.push(Criterion {
                id: "check:web-accessibility".into(),
                text: "Optional web accessibility claims pass: controls named, image alt, document lang".into(),
                source: CONFIG_RELATIVE.into(),
            });
        }
    }
    if project.kind == ProjectKind::Desktop && phase_id == "verify" {
        unknowns.push(Unknown {
            id: "desktop-runtime-smoke".into(),
            criterion: None,
            kind: Some(CheckKind::Smoke),
            text: "The native app window was not launched in the gate sandbox; only the project build script was checked.".into(),
            value: Some("no display in sandbox".into()),
        });
    }

    let brief = read_project_text(folder, "brief.md");
    let spec = read_project_text(folder, "spec.md");
    if let Some(text) = &brief {
        criteria.extend(criteria_from_markdown(text, "brief.md", "brief", 25));
    } else {
        unknowns.push(Unknown {
            id: "brief-missing".into(),
            criterion: None,
            kind: None,
            text: "brief.md is not present in the project folder; acceptance criteria come from the blueprint only.".into(),
            value: Some("brief.md missing".into()),
        });
    }
    if let Some(text) = &spec {
        criteria.extend(criteria_from_markdown(text, "spec.md", "spec", 25));
    } else if phase_id != "brief" {
        unknowns.push(Unknown {
            id: "spec-missing".into(),
            criterion: None,
            kind: None,
            text: "spec.md is not present in the project folder; acceptance criteria come from brief.md and the blueprint only.".into(),
            value: Some("spec.md missing".into()),
        });
    }

    AcceptanceContract {
        phase: phase_id.into(),
        criteria,
        checks,
        unknowns,
        threshold: config.threshold,
        max_rounds: config.max_rounds,
    }
}

/// Parses structured `ADA_CLAIM|…` and `ADA_UNKNOWN|…` lines printed by project gates/tests.
pub fn parse_structured_output(
    output: &str,
    default_kind: CheckKind,
) -> (Vec<Claim>, Vec<Unknown>) {
    let mut claims = Vec::new();
    let mut unknowns = Vec::new();
    for line in output.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("ADA_CLAIM") {
            let fields: Vec<&str> = rest.split('|').map(str::trim).collect();
            if fields.len() < 4 {
                continue;
            }
            let passed = matches!(fields[1].to_ascii_lowercase().as_str(), "1" | "true" | "ok");
            let id = fields[2];
            let text = fields[3];
            if id.is_empty() || text.is_empty() {
                continue;
            }
            let mut claim = Claim {
                id: id.into(),
                criterion: None,
                kind: default_kind,
                text: text.into(),
                passed,
                expected: None,
                actual: None,
                artifact: None,
            };
            for field in &fields[4..] {
                if let Some(value) = field.strip_prefix("expected=") {
                    claim.expected = Some(value.trim().into());
                } else if let Some(value) = field.strip_prefix("actual=") {
                    claim.actual = Some(value.trim().into());
                } else if let Some(value) = field.strip_prefix("criterion=") {
                    claim.criterion = Some(value.trim().into());
                } else if let Some(value) = field.strip_prefix("kind=") {
                    if let Some(kind) = CheckKind::parse(value) {
                        claim.kind = kind;
                    }
                }
            }
            claims.push(claim);
        } else if let Some(rest) = line.strip_prefix("ADA_UNKNOWN") {
            let fields: Vec<&str> = rest.split('|').map(str::trim).collect();
            if fields.len() < 3 {
                continue;
            }
            let id = fields[1];
            let text = fields[2];
            if id.is_empty() || text.is_empty() {
                continue;
            }
            let mut unknown = Unknown {
                id: id.into(),
                criterion: None,
                kind: Some(default_kind),
                text: text.into(),
                value: None,
            };
            for field in &fields[3..] {
                if let Some(value) = field.strip_prefix("value=") {
                    unknown.value = Some(value.trim().into());
                } else if let Some(value) = field.strip_prefix("criterion=") {
                    unknown.criterion = Some(value.trim().into());
                } else if let Some(value) = field.strip_prefix("kind=") {
                    unknown.kind = CheckKind::parse(value);
                }
            }
            unknowns.push(unknown);
        }
    }
    (claims, unknowns)
}

/// Parses `ADA_SKIP|id|reason|kind=...|noTestsRan=0|1` lines printed by gates/scripts that
/// explicitly skip optional checks or report that no tests ran. Skipped entries are not failures
/// and are not counted as passed.
pub fn parse_skipped_output(output: &str) -> Vec<SkippedCheck> {
    let mut skipped = Vec::new();
    for line in output.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("ADA_SKIP") else {
            continue;
        };
        let rest = rest.trim_start();
        let rest = rest.strip_prefix('|').unwrap_or(rest);
        let fields: Vec<&str> = rest.split('|').map(str::trim).collect();
        if fields.len() < 2 {
            continue;
        }
        let id = fields[0];
        let reason = fields[1];
        if id.is_empty() || reason.is_empty() {
            continue;
        }
        let mut entry = SkippedCheck {
            id: id.into(),
            kind: None,
            title: None,
            reason: reason.into(),
            required: false,
            no_tests_ran: false,
        };
        for field in &fields[2..] {
            if let Some(value) = field.strip_prefix("kind=") {
                entry.kind = CheckKind::parse(value);
            } else if let Some(value) = field.strip_prefix("noTestsRan=") {
                entry.no_tests_ran =
                    matches!(value.to_ascii_lowercase().as_str(), "1" | "true" | "yes");
            } else if let Some(value) = field.strip_prefix("required=") {
                entry.required =
                    matches!(value.to_ascii_lowercase().as_str(), "1" | "true" | "yes");
            } else if let Some(value) = field.strip_prefix("title=") {
                entry.title = Some(value.to_string());
            }
        }
        skipped.push(entry);
    }
    skipped
}

/// Renders one skipped entry as a structured line for scripts/logs (`ADA_SKIP|...`).
pub fn skipped_line(entry: &SkippedCheck) -> String {
    let mut fields = vec![
        "ADA_SKIP".to_owned(),
        entry.id.clone(),
        entry.reason.clone(),
    ];
    if let Some(kind) = entry.kind {
        fields.push(format!("kind={}", kind.label()));
    }
    if entry.required {
        fields.push("required=1".into());
    }
    if entry.no_tests_ran {
        fields.push("noTestsRan=1".into());
    }
    fields.join(" | ")
}

fn first_error(checks: &[CheckResult]) -> Option<&str> {
    checks
        .iter()
        .find(|check| !check.passed && !check.is_skipped() && check.required)
        .or_else(|| {
            checks
                .iter()
                .find(|check| !check.passed && !check.is_skipped())
        })
        .and_then(|check| check.error.as_deref())
}

pub fn error_is_non_refinable(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    lower.contains("bubblewrap")
        || lower.contains("bwrap")
        || lower.contains("only available on linux")
        || lower.contains("sandbox-exec")
        || lower.contains("appcontainer")
        || lower.contains("windows sandbox")
        || lower.contains("ada-sandbox")
        || lower.contains("sandbox-unavailable")
        || lower.contains("sandbox is unavailable")
        || lower.contains("sandbox failed")
        || lower.contains("sandbox refused")
        || (lower.contains("cannot start") && lower.contains("sandbox"))
        || lower.contains("timed out")
        || lower.contains("could not create")
        || lower.contains("choose a project directory")
        || lower.contains("invalid project")
}

fn check_is_refinable(check: &CheckResult) -> bool {
    !check
        .error
        .as_deref()
        .is_some_and(error_is_non_refinable)
}

#[derive(Debug, Clone)]
struct HtmlTag {
    name: String,
    attrs: Vec<(String, String)>,
    start: usize,
    end: usize,
    closing: bool,
}

impl HtmlTag {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

fn parse_html_tags(source: &str) -> Vec<HtmlTag> {
    let bytes = source.as_bytes();
    let lower = source.to_ascii_lowercase();
    let len = bytes.len();
    let mut tags = Vec::new();
    let mut pos = 0usize;
    while pos < len {
        let Some(relative) = source[pos..].find('<') else {
            break;
        };
        let start = pos + relative;
        if source[start..].starts_with("<!--") {
            if let Some(offset) = source[start + 4..].find("-->") {
                pos = start + 4 + offset + 3;
                continue;
            }
            break;
        }
        if source[start..].starts_with("<!") || source[start..].starts_with("<?") {
            if let Some(offset) = source[start..].find('>') {
                pos = start + offset + 1;
                continue;
            }
            break;
        }
        let closing = source[start..].starts_with("</");
        let mut cursor = start + if closing { 2 } else { 1 };
        let name_start = cursor;
        while cursor < len {
            let byte = bytes[cursor];
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b':' | b'_') {
                cursor += 1;
            } else {
                break;
            }
        }
        let name = lower[name_start..cursor].to_string();
        if name.is_empty() {
            pos = start + 1;
            continue;
        }
        if closing {
            let Some(offset) = source[cursor..].find('>') else {
                break;
            };
            let end = cursor + offset + 1;
            tags.push(HtmlTag {
                name,
                attrs: Vec::new(),
                start,
                end,
                closing: true,
            });
            pos = end;
            continue;
        }
        let mut attrs = Vec::new();
        let mut self_closing = false;
        while cursor < len {
            while cursor < len && bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            if cursor >= len {
                break;
            }
            if bytes[cursor] == b'>' {
                cursor += 1;
                break;
            }
            if bytes[cursor] == b'/' {
                self_closing = true;
                cursor += 1;
                continue;
            }
            let attr_start = cursor;
            while cursor < len
                && !bytes[cursor].is_ascii_whitespace()
                && !matches!(bytes[cursor], b'=' | b'>' | b'/')
            {
                cursor += 1;
            }
            let attr_name = lower[attr_start..cursor].to_string();
            if attr_name.is_empty() {
                cursor += 1;
                continue;
            }
            while cursor < len && bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            let mut value = String::new();
            if cursor < len && bytes[cursor] == b'=' {
                cursor += 1;
                while cursor < len && bytes[cursor].is_ascii_whitespace() {
                    cursor += 1;
                }
                if cursor < len {
                    let quote = bytes[cursor];
                    if quote == b'"' || quote == b'\'' {
                        cursor += 1;
                        let value_start = cursor;
                        while cursor < len && bytes[cursor] != quote {
                            cursor += 1;
                        }
                        value = source[value_start..cursor].to_string();
                        if cursor < len {
                            cursor += 1;
                        }
                    } else {
                        let value_start = cursor;
                        while cursor < len
                            && !bytes[cursor].is_ascii_whitespace()
                            && bytes[cursor] != b'>'
                        {
                            cursor += 1;
                        }
                        value = source[value_start..cursor].to_string();
                    }
                }
            }
            attrs.push((attr_name, value));
        }
        let end = cursor;
        tags.push(HtmlTag {
            name: name.clone(),
            attrs,
            start,
            end,
            closing: false,
        });
        pos = end;
        if matches!(name.as_str(), "script" | "style") && !self_closing {
            let close = format!("</{name}");
            if let Some(offset) = lower[pos..].find(&close) {
                let close_pos = pos + offset;
                if let Some(gt) = source[close_pos..].find('>') {
                    pos = close_pos + gt + 1;
                } else {
                    break;
                }
            } else {
                break;
            }
        }
    }
    tags
}

fn matching_close(tags: &[HtmlTag], open_index: usize) -> Option<usize> {
    let name = tags[open_index].name.as_str();
    let mut depth = 0usize;
    for (index, tag) in tags.iter().enumerate().skip(open_index + 1) {
        if tag.name != name {
            continue;
        }
        if tag.closing {
            if depth == 0 {
                return Some(index);
            }
            depth -= 1;
        } else {
            depth += 1;
        }
    }
    None
}

fn visible_text(source: &str, tags: &[HtmlTag], from: usize, to: usize) -> String {
    let mut out = String::new();
    let mut cursor = from;
    for tag in tags
        .iter()
        .filter(|tag| tag.start >= from && tag.end <= to)
    {
        out.push_str(&source[cursor.min(tag.start)..tag.start]);
        if !tag.closing
            && let Some(alt) = tag.attr("alt")
            && !alt.trim().is_empty()
        {
            out.push(' ');
            out.push_str(alt);
        }
        cursor = tag.end;
    }
    if cursor <= to {
        out.push_str(&source[cursor..to]);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn label_information(tags: &[HtmlTag], source: &str) -> (std::collections::BTreeSet<String>, Vec<(usize, usize)>) {
    let mut labels_for = std::collections::BTreeSet::new();
    let mut ranges = Vec::new();
    for (index, tag) in tags.iter().enumerate() {
        if tag.closing || tag.name != "label" {
            continue;
        }
        let Some(close_index) = matching_close(tags, index) else {
            continue;
        };
        let close = &tags[close_index];
        let text = visible_text(source, tags, tag.end, close.start);
        ranges.push((tag.start, close.end));
        if let Some(target) = tag.attr("for")
            && !target.trim().is_empty()
            && (!text.is_empty() || tags[tag_index_after(tags, index)..close_index]
                .iter()
                .any(|inner| matches!(inner.name.as_str(), "input" | "select" | "textarea" | "button")))
        {
            labels_for.insert(target.trim().to_owned());
        }
    }
    (labels_for, ranges)
}

fn tag_index_after(tags: &[HtmlTag], index: usize) -> usize {
    (index + 1).min(tags.len())
}

fn control_has_accessible_name(
    source: &str,
    tags: &[HtmlTag],
    index: usize,
    tag: &HtmlTag,
    labels_for: &std::collections::BTreeSet<String>,
    label_ranges: &[(usize, usize)],
) -> bool {
    for attribute in ["aria-label", "aria-labelledby", "title"] {
        if tag.attr(attribute).is_some_and(|value| !value.trim().is_empty()) {
            return true;
        }
    }
    if tag.name == "input" {
        let input_type = tag.attr("type").unwrap_or("text").to_ascii_lowercase();
        if matches!(input_type.as_str(), "submit" | "button" | "reset")
            && tag.attr("value").is_some_and(|value| !value.trim().is_empty())
        {
            return true;
        }
        if input_type == "image"
            && tag.attr("alt").is_some_and(|value| !value.trim().is_empty())
        {
            return true;
        }
    }
    if tag
        .attr("id")
        .is_some_and(|id| labels_for.contains(id.trim()))
    {
        return true;
    }
    if label_ranges
        .iter()
        .any(|(start, end)| tag.start >= *start && tag.end <= *end)
    {
        return true;
    }
    if matches!(tag.name.as_str(), "input" | "img") {
        return false;
    }
    let text = matching_close(tags, index)
        .map(|close| visible_text(source, tags, tag.end, tags[close].start))
        .unwrap_or_default();
    !text.is_empty()
}

/// Static analysis of optional web accessibility claims (accessible control names, image `alt`
/// and document `lang`) for the Builder and any host caller. Independent claims; returns an empty
/// list when the optional configuration is disabled.
pub fn analyze_web_accessibility(folder: &Path, config: &WebAccessibilityConfig) -> Vec<Claim> {
    if !config.enabled {
        return Vec::new();
    }
    let mut files: Vec<std::path::PathBuf> = Vec::new();
    for entry in walkdir::WalkDir::new(folder)
        .follow_root_links(false)
        .into_iter()
        .filter_map(Result::ok)
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let Ok(relative) = entry.path().strip_prefix(folder) else {
            continue;
        };
        let hidden = relative.components().any(|component| match component {
            std::path::Component::Normal(name) => {
                let name = name.to_string_lossy();
                name.starts_with('.')
                    || matches!(name.as_ref(), "node_modules" | "dist" | "target")
            }
            _ => false,
        });
        if hidden {
            continue;
        }
        let extension = entry
            .path()
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if matches!(extension.as_str(), "html" | "htm") {
            files.push(entry.path().to_path_buf());
        }
    }
    files.sort();
    let mut image_failures = Vec::new();
    let mut image_count = 0usize;
    let mut control_failures = Vec::new();
    let mut control_count = 0usize;
    let mut lang_failures = Vec::new();
    let mut lang_actuals = Vec::new();
    for path in &files {
        let relative = path.strip_prefix(folder).unwrap_or(path).display();
        let Ok(source) = std::fs::read_to_string(path) else {
            let message = format!("{relative}: unreadable HTML document");
            image_failures.push(message.clone());
            control_failures.push(message.clone());
            lang_failures.push(message);
            continue;
        };
        let tags = parse_html_tags(&source);
        let html_tag = tags
            .iter()
            .find(|tag| !tag.closing && tag.name == "html");
        match html_tag.and_then(|tag| tag.attr("lang")) {
            Some(lang) if !lang.trim().is_empty() => {
                let lang = lang.trim();
                lang_actuals.push(lang.to_owned());
                if let Some(expected) = &config.language {
                    let actual = lang.to_ascii_lowercase();
                    if actual != *expected && !actual.starts_with(&format!("{expected}-")) {
                        lang_failures.push(format!(
                            "{relative}: lang={lang} does not match {expected}"
                        ));
                    }
                }
            }
            _ => {
                let detail = if html_tag.is_none() {
                    "missing <html> root"
                } else {
                    "html lang missing or empty"
                };
                lang_failures.push(format!("{relative}: {detail}"));
            }
        }
        let (labels_for, label_ranges) = label_information(&tags, &source);
        for (index, tag) in tags.iter().enumerate() {
            if tag.closing {
                continue;
            }
            if tag.name == "img" {
                image_count += 1;
                if tag.attr("alt").is_none() {
                    let src = tag
                        .attr("src")
                        .map(|src| format!(" ({src})"))
                        .unwrap_or_default();
                    image_failures.push(format!("{relative}: <img> without alt{src}"));
                }
            }
            let is_control = match tag.name.as_str() {
                "button" | "select" | "textarea" => true,
                "a" => tag.attr("href").is_some(),
                "input" => tag
                    .attr("type")
                    .map(|kind| !kind.eq_ignore_ascii_case("hidden"))
                    .unwrap_or(true),
                _ => tag.attr("role").is_some_and(|role| {
                    matches!(
                        role.to_ascii_lowercase().as_str(),
                        "button" | "link" | "checkbox" | "switch" | "tab"
                    )
                }),
            };
            if !is_control {
                continue;
            }
            control_count += 1;
            if !control_has_accessible_name(
                &source,
                &tags,
                index,
                tag,
                &labels_for,
                &label_ranges,
            ) {
                let id = tag
                    .attr("id")
                    .map(|id| format!(" (#{id})"))
                    .unwrap_or_default();
                control_failures.push(format!(
                    "{relative}: <{}> without accessible name{id}",
                    tag.name
                ));
            }
        }
    }
    let mut claims = Vec::new();
    if config.image_alt {
        let passed = !files.is_empty() && image_failures.is_empty();
        let actual = if files.is_empty() {
            "no HTML documents found".to_owned()
        } else if !image_failures.is_empty() {
            format!(
                "missing alt: {}",
                image_failures
                    .iter()
                    .take(5)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("; ")
            )
        } else {
            format!("{image_count} image(s) declare alt")
        };
        claims.push(Claim {
            id: "a11y-image-alt".into(),
            criterion: None,
            kind: CheckKind::Accessibility,
            text: "Every image declares an alt attribute".into(),
            passed,
            expected: Some("every <img> has an alt attribute".into()),
            actual: Some(actual),
            artifact: None,
        });
    }
    if config.controls_named {
        let passed = !files.is_empty() && control_failures.is_empty();
        let actual = if files.is_empty() {
            "no HTML documents found".to_owned()
        } else if !control_failures.is_empty() {
            format!(
                "unnamed controls: {}",
                control_failures
                    .iter()
                    .take(5)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("; ")
            )
        } else {
            format!("{control_count} control(s) have accessible names")
        };
        claims.push(Claim {
            id: "a11y-controls-named".into(),
            criterion: None,
            kind: CheckKind::Accessibility,
            text: "Every interactive control has an accessible name".into(),
            passed,
            expected: Some("every interactive control has an accessible name".into()),
            actual: Some(actual),
            artifact: None,
        });
    }
    if config.lang {
        let passed = !files.is_empty() && lang_failures.is_empty();
        let (expected, actual) = if files.is_empty() {
            (
                "html root declares a lang attribute".to_owned(),
                "no HTML documents found".to_owned(),
            )
        } else if !lang_failures.is_empty() {
            (
                config
                    .language
                    .as_ref()
                    .map(|language| format!("html lang declares `{language}`"))
                    .unwrap_or_else(|| "html root declares a lang attribute".into()),
                lang_failures
                    .iter()
                    .take(5)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("; "),
            )
        } else {
            (
                config
                    .language
                    .as_ref()
                    .map(|language| format!("html lang declares `{language}`"))
                    .unwrap_or_else(|| "html root declares a lang attribute".into()),
                format!("html lang={}", lang_actuals.join(", ")),
            )
        };
        claims.push(Claim {
            id: "a11y-lang".into(),
            criterion: None,
            kind: CheckKind::Language,
            text: "The document declares its language".into(),
            passed,
            expected: Some(expected),
            actual: Some(actual),
            artifact: None,
        });
    }
    claims
}

impl AcceptanceReport {
    /// Assembles a report with the default unknown policy: open unknowns block `passed`.
    pub fn assemble(
        run_id: &str,
        contract: &AcceptanceContract,
        round: u8,
        checks: Vec<CheckResult>,
        extra_unknowns: Vec<Unknown>,
    ) -> Self {
        Self::assemble_with_policy(
            run_id,
            contract,
            round,
            checks,
            extra_unknowns,
            UnknownPolicy::Block,
        )
    }

    /// Assembles a report with an explicit unknown policy. `passed` requires every required check
    /// to pass, `score >= threshold`, and no open unknown unless the policy is `Allow`.
    pub fn assemble_with_policy(
        run_id: &str,
        contract: &AcceptanceContract,
        round: u8,
        checks: Vec<CheckResult>,
        extra_unknowns: Vec<Unknown>,
        unknown_policy: UnknownPolicy,
    ) -> Self {
        let artifact = artifact_relative(run_id, &contract.phase, round);
        let mut checks = checks;
        let mut marker_skips: Vec<SkippedCheck> = Vec::new();
        for check in &mut checks {
            let markers = parse_skipped_output(&check.output);
            if let Some(marker) = markers.iter().find(|marker| marker.id == check.id) {
                let reason = marker.reason.clone();
                let no_tests_ran = marker.no_tests_ran;
                check.passed = false;
                check.error = Some(skip_marker(&reason, no_tests_ran));
                check.claims.clear();
            }
            for marker in markers {
                if marker.id != check.id && !marker_skips.iter().any(|entry| entry.id == marker.id)
                {
                    marker_skips.push(marker);
                }
            }
        }
        for check in &mut checks {
            for claim in &mut check.claims {
                if claim.artifact.is_none() {
                    claim.artifact = Some(artifact.clone());
                }
            }
        }
        let mut skipped: Vec<SkippedCheck> = checks
            .iter()
            .filter(|check| check.is_skipped())
            .map(|check| SkippedCheck {
                id: check.id.clone(),
                kind: Some(check.kind),
                title: Some(check.title.clone()),
                reason: check.skip_reason().unwrap_or("skipped").to_owned(),
                required: check.required,
                no_tests_ran: check.no_tests_ran(),
            })
            .collect();
        for marker in marker_skips {
            if !skipped.iter().any(|entry| entry.id == marker.id) {
                skipped.push(marker);
            }
        }
        for unknown in &contract.unknowns {
            let tests_unknown = unknown.id == "tests"
                && (unknown.kind == Some(CheckKind::Tests)
                    || unknown.text.contains(".ada-tests.sh")
                    || unknown.text.to_ascii_lowercase().contains("tests were not run"));
            if tests_unknown && !skipped.iter().any(|entry| entry.id == "tests") {
                skipped.push(SkippedCheck {
                    id: "tests".into(),
                    kind: Some(CheckKind::Tests),
                    title: Some("Run the project test script".into()),
                    reason: unknown.text.clone(),
                    required: false,
                    no_tests_ran: true,
                });
            }
        }
        let no_tests_ran = skipped.iter().any(|entry| entry.no_tests_ran);
        let claims: Vec<Claim> = checks
            .iter()
            .filter(|check| !check.is_skipped())
            .flat_map(|check| check.claims.iter().cloned())
            .collect();
        let covered: std::collections::BTreeSet<&str> = claims
            .iter()
            .filter_map(|claim| claim.criterion.as_deref())
            .collect();
        let mut unknowns: Vec<Unknown> = contract.unknowns.clone();
        unknowns.extend(extra_unknowns);
        for check in &checks {
            unknowns.extend(check.unknowns.iter().cloned());
        }
        for criterion in &contract.criteria {
            if !covered.contains(criterion.id.as_str()) {
                unknowns.push(Unknown {
                    id: format!("criterion:{}", criterion.id),
                    criterion: Some(criterion.id.clone()),
                    kind: None,
                    text: format!(
                        "Criterion from {} was not automatically verified: {}",
                        criterion.source, criterion.text
                    ),
                    value: Some(criterion.text.clone()),
                });
            }
        }
        let active_checks: Vec<&CheckResult> = checks
            .iter()
            .filter(|check| !check.is_skipped())
            .collect();
        let total_weight: u32 = active_checks
            .iter()
            .map(|check| check.weight.max(1))
            .sum();
        let passed_weight: u32 = active_checks
            .iter()
            .filter(|check| check.passed)
            .map(|check| check.weight.max(1))
            .sum();
        let score = if total_weight == 0 {
            1.0
        } else {
            f64::from(passed_weight) / f64::from(total_weight)
        };
        let required_ok = active_checks
            .iter()
            .all(|check| !check.required || check.passed);
        let required_skipped: Vec<&SkippedCheck> =
            skipped.iter().filter(|entry| entry.required).collect();
        let unknowns_ok = unknowns.is_empty() || unknown_policy == UnknownPolicy::Allow;
        let passed = required_ok
            && required_skipped.is_empty()
            && score + 1e-9 >= contract.threshold
            && unknowns_ok;
        let failed_checks: Vec<&CheckResult> = active_checks
            .iter()
            .copied()
            .filter(|check| !check.passed)
            .collect();
        let refinable = if passed {
            true
        } else {
            failed_checks.iter().all(|check| check_is_refinable(check))
        };
        let stop_reason = if passed {
            None
        } else if !refinable {
            Some(format!(
                "Non-refinable failure: {}",
                first_error(&checks).unwrap_or("acceptance check could not run")
            ))
        } else if failed_checks.is_empty() && !required_skipped.is_empty() {
            Some(format!(
                "Required check skipped: {} — {}",
                required_skipped[0].id, required_skipped[0].reason
            ))
        } else if round + 1 >= contract.max_rounds {
            Some(format!(
                "Refinement limit reached: {} of {} rounds used.",
                round + 1,
                contract.max_rounds
            ))
        } else {
            None
        };
        Self {
            run_id: run_id.into(),
            phase: contract.phase.clone(),
            round,
            max_rounds: contract.max_rounds,
            threshold: contract.threshold,
            score,
            passed,
            refinable,
            stop_reason,
            artifacts: vec![artifact],
            criteria: contract.criteria.clone(),
            checks,
            claims,
            unknowns,
            skipped,
            no_tests_ran,
        }
    }

    /// True when the failed report should open another refinement round.
    pub fn can_refine(&self) -> bool {
        !self.passed && self.refinable && self.round + 1 < self.max_rounds
    }

    pub fn failed_claims(&self) -> Vec<&Claim> {
        self.claims.iter().filter(|claim| !claim.passed).collect()
    }

    pub fn failure_summary(&self) -> String {
        let mut summary = if self.passed {
            format!(
                "Acceptance checks passed (round {} of {}, score {:.2}).",
                self.round + 1,
                self.max_rounds,
                self.score
            )
        } else {
            format!(
                "Acceptance checks failed (round {} of {}, score {:.2}, threshold {:.2}).",
                self.round + 1,
                self.max_rounds,
                self.score,
                self.threshold
            )
        };
        if let Some(reason) = &self.stop_reason {
            summary.push(' ');
            summary.push_str(reason);
        }
        if !self.passed && !self.unknowns.is_empty() {
            summary.push_str(&format!(
                " Blocked by {} open unknown{}:",
                self.unknowns.len(),
                if self.unknowns.len() == 1 { "" } else { "s" }
            ));
            for unknown in self.unknowns.iter().take(5) {
                summary.push_str(&format!(" [{}] {}", unknown.id, unknown.text));
                if let Some(value) = &unknown.value {
                    summary.push_str(&format!(" (value: {value})"));
                }
                summary.push(';');
            }
        }
        let failed = self.failed_claims();
        if !failed.is_empty() {
            summary.push_str(" Failed claims:");
            for claim in failed.iter().take(5) {
                summary.push_str(&format!(" [{}] {}", claim.id, claim.text));
                if let Some(actual) = &claim.actual {
                    summary.push_str(&format!(" (actual: {actual})"));
                }
                if let Some(expected) = &claim.expected {
                    summary.push_str(&format!(" (expected: {expected})"));
                }
                summary.push(';');
            }
        } else if let Some(error) = first_error(&self.checks) {
            summary.push(' ');
            summary.push_str(error);
        }
        if !self.skipped.is_empty() {
            summary.push_str(" Skipped (not failures, not verified):");
            if self.no_tests_ran {
                summary.push_str(" no tests ran;");
            }
            for entry in self.skipped.iter().take(5) {
                summary.push_str(&format!(" [{}] {}", entry.id, entry.reason));
                if entry.no_tests_ran {
                    summary.push_str(" (no tests ran)");
                }
                summary.push(';');
            }
        }
        if let Some(artifact) = self.artifacts.first() {
            summary.push_str(&format!(" Artifact: {artifact}"));
        }
        redact_and_bound(&summary)
    }

    /// Structured prompt block for a refinement round: priorities, failed claims with exact
    /// values, artifact paths and visible unknowns.
    pub fn refinement_feedback(
        &self,
        previous_error: Option<&str>,
        env: &crate::prompt_env::PromptEnvironment,
    ) -> String {
        let remaining = self.max_rounds.saturating_sub(self.round + 1);
        let mut out = format!(
            "Check round {} of {} failed. Score {:.2}; threshold {:.2}. Refinement attempts remaining after that failed round: {}.\n",
            self.round + 1,
            self.max_rounds,
            self.score,
            self.threshold,
            remaining
        );
        if !self.unknowns.is_empty() {
            out.push_str(&format!(
                "Open unknowns block acceptance ({}).\n",
                self.unknowns.len()
            ));
        }
        if let Some(reason) = &self.stop_reason {
            out.push_str(&format!("Stop reason: {reason}\n"));
        }
        if let Some(artifact) = self.artifacts.first() {
            out.push_str(&format!("Acceptance report artifact: {artifact}\n"));
        }
        let mut failed_checks: Vec<&CheckResult> = self
            .checks
            .iter()
            .filter(|check| !check.passed && !check.is_skipped())
            .collect();
        failed_checks.sort_by_key(|check| {
            (
                if check.required { 0 } else { 1 },
                std::cmp::Reverse(check.weight),
            )
        });
        if !failed_checks.is_empty() {
            out.push_str("\nPrioritized failures (fix the highest priority first):\n");
            for (index, check) in failed_checks.iter().enumerate() {
                out.push_str(&format!(
                    "P{} [{}] {} ({}){}\n",
                    index + 1,
                    check.kind.label(),
                    check.id,
                    check.title,
                    if check.required { ", required" } else { "" }
                ));
                if let Some(code) = check.exit_code {
                    out.push_str(&format!("  exit code: {code}\n"));
                }
                if let Some(error) = &check.error {
                    out.push_str(&format!("  error: {error}\n"));
                }
                for claim in check.claims.iter().filter(|claim| !claim.passed) {
                    out.push_str(&format!("  claim {}: FAILED — {}\n", claim.id, claim.text));
                    if let Some(expected) = &claim.expected {
                        out.push_str(&format!("    expected: {expected}\n"));
                    }
                    if let Some(actual) = &claim.actual {
                        out.push_str(&format!("    actual: {actual}\n"));
                    }
                    if let Some(artifact) = &claim.artifact {
                        out.push_str(&format!("    artifact: {artifact}\n"));
                    }
                }
            }
        }
        let failed_claims = self.failed_claims();
        if !failed_claims.is_empty() {
            out.push_str("\nFailed claims summary:\n");
            for claim in &failed_claims {
                out.push_str(&format!("- [{}] {}", claim.id, claim.text));
                if let Some(expected) = &claim.expected {
                    out.push_str(&format!(" | expected={expected}"));
                }
                if let Some(actual) = &claim.actual {
                    out.push_str(&format!(" | actual={actual}"));
                }
                if let Some(artifact) = &claim.artifact {
                    out.push_str(&format!(" | artifact={artifact}"));
                }
                out.push('\n');
            }
        }
        if !self.unknowns.is_empty() {
            out.push_str("\nUnknowns (not verified; do not present them as done):\n");
            for unknown in self.unknowns.iter().take(25) {
                out.push_str(&format!("- [{}] {}", unknown.id, unknown.text));
                if let Some(value) = &unknown.value {
                    out.push_str(&format!(" | value={value}"));
                }
                out.push('\n');
            }
        }
        if !self.skipped.is_empty() {
            out.push_str("\nSkipped checks (not failures; not verified, do not present them as passed):\n");
            for entry in self.skipped.iter().take(25) {
                out.push_str(&format!("- [{}] {}", entry.id, entry.reason));
                if entry.no_tests_ran {
                    out.push_str(" | no tests ran");
                }
                out.push('\n');
            }
        }
        if let Some(error) = previous_error
            && !error.trim().is_empty()
        {
            out.push_str(&format!("\nPrevious failure message:\n{}\n", error.trim()));
        }
        let plan = env.script_plan();
        let selfcheck = if plan.available {
            format!(
                "run `{}` before finishing (detected shell: {})",
                plan.selfcheck.command, env.shell_label()
            )
        } else {
            format!(
                "no executable shell was detected, so `{}` cannot run here; use the available native checks and declare that limitation under unknowns",
                plan.selfcheck_name()
            )
        };
        out.push_str(&format!(
            "\nGate sandbox: {}.\nFix the failures above in the project folder. Self-check: {selfcheck} and make sure every required check passes; if something still cannot be verified, report it under unknowns instead of claiming success.\n",
            crate::prompt_env::sandbox_text(env)
        ));
        redact_and_bound(&out)
    }

}

/// Prompt block describing the phase acceptance contract and self-check command.
pub fn contract_prompt(
    contract: &AcceptanceContract,
    env: &crate::prompt_env::PromptEnvironment,
) -> String {
    let mut out = String::new();
    out.push_str("\n\nAcceptance contract for this phase:");
    out.push_str(&format!(
        "\nThreshold: {:.2}; refinement rounds: up to {} total attempts. Configure with {} ({{\"threshold\": 0.0-1.0, \"maxRounds\": 3-6, \"allowUnknowns\": false, \"webAccessibility\": {{\"enabled\": false, \"controlsNamed\": true, \"imageAlt\": true, \"lang\": true, \"language\": \"es\"}}}}). Open unknowns block acceptance unless allowUnknowns is explicitly true. Optional web accessibility claims are independent from the base checks and disabled unless webAccessibility.enabled is true.",
        contract.threshold, contract.max_rounds, CONFIG_RELATIVE
    ));
    if !contract.criteria.is_empty() {
        out.push_str("\nCriteria:");
        for criterion in &contract.criteria {
            out.push_str(&format!(
                "\n- [{}] ({}) {}",
                criterion.id, criterion.source, criterion.text
            ));
        }
    }
    if !contract.checks.is_empty() {
        out.push_str("\nDeterministic checks:");
        for check in &contract.checks {
            let detail = check
                .command
                .clone()
                .unwrap_or_else(|| check.title.clone());
            out.push_str(&format!(
                "\n- {} [{}]{}: {}",
                check.id,
                check.kind.label(),
                if check.required { " required" } else { "" },
                detail
            ));
        }
    }
    if !contract.unknowns.is_empty() {
        out.push_str("\nKnown unknowns:");
        for unknown in &contract.unknowns {
            out.push_str(&format!("\n- [{}] {}", unknown.id, unknown.text));
        }
    }
    out.push_str("\n\n");
    out.push_str(&env.environment_block());
    let plan = env.script_plan();
    let selfcheck = if plan.available {
        format!(
            "run `{}` with the detected shell ({}) at {}",
            plan.selfcheck.command,
            env.shell_label(),
            env.shell()
                .map(|shell| shell.program.display().to_string())
                .unwrap_or_else(|| "not detected".into())
        )
    } else {
        format!(
            "no executable shell was detected in the runtime environment, so `{}` cannot be executed here; use the available native checks and declare that limitation under unknowns instead of promising a shell",
            plan.selfcheck_name()
        )
    };
    let sandbox_sentence = if env.runtime.sandbox.available {
        format!(
            "It is not the pipeline gate: the gate runs every check inside {} with no network access and an empty HOME, and required checks that only run there (RenderAssets and $ADA_PIPELINE_* commands) are reported as NOT RUN and fail the self-check rather than passing.",
            crate::prompt_env::sandbox_text(env)
        )
    } else {
        format!(
            "The gate cannot run confined checks here because no sandbox backend is available ({}); report required checks that cannot run as NOT RUN or unknown and never present them as passed.",
            crate::prompt_env::sandbox_text(env)
        )
    };
    out.push_str(&format!(
        "\n\nSelf-check before finishing: {selfcheck}. It runs the project-local deterministic checks in the detected shell and prints failures with exact commands, paths and values. {sandbox_sentence} Fix every failure it reports. Never claim an unknown as verified."
    ));
    out
}

fn redact_and_bound(text: &str) -> String {
    let redacted = ada_store::redact::redact_text(text);
    redacted.chars().take(12000).collect()
}

/// Writes the report JSON into the project runtime area (`.ada/pipeline/<run>/<phase>/`).
/// Never writes into the ADA repository.
pub fn write_artifact(folder: &Path, report: &AcceptanceReport) -> io::Result<()> {
    let relative = report
        .artifacts
        .first()
        .cloned()
        .unwrap_or_else(|| artifact_relative(&report.run_id, &report.phase, report.round));
    let path = folder.join(&relative);
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("acceptance artifact has no parent directory"))?;
    std::fs::create_dir_all(parent)?;
    let bytes = serde_json::to_vec_pretty(report).map_err(io::Error::other)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(&bytes)?;
    file.flush()?;
    file.persist(&path).map_err(|error| error.error)?;
    Ok(())
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn output_shell_test(output: &str) -> String {
    if output.contains(['*', '?']) {
        let prefix: Vec<&str> = output
            .split('/')
            .take_while(|part| !part.contains(['*', '?']))
            .collect();
        let base = if prefix.is_empty() {
            ".".to_owned()
        } else {
            prefix.join("/")
        };
        let pattern = if output.starts_with("./") {
            output.to_owned()
        } else {
            format!("./{output}")
        };
        format!(
            "[ -d {} ] && find {} -type f -path {} -print -quit | grep -q .",
            shell_quote(&base),
            shell_quote(&base),
            shell_quote(&pattern)
        )
    } else {
        format!("test -f {}", shell_quote(output))
    }
}

fn project_files_shell(extensions: &[String]) -> String {
    let names: Vec<String> = extensions
        .iter()
        .map(|ext| format!("-name {}", shell_quote(&format!("*.{ext}"))))
        .collect();
    format!(
        "find . -type f \\( {} \\) ! -path './.*' ! -path './node_modules/*' ! -path './dist/*' ! -path './target/*' -print -quit | grep -q .",
        names.join(" -o ")
    )
}

fn ps_escape(value: &str) -> String {
    value.replace('\'', "''")
}

fn ps_project_files_expression(extensions: &[String]) -> String {
    let exts: Vec<String> = extensions
        .iter()
        .map(|ext| format!("'{}'", ps_escape(&ext.to_ascii_lowercase())))
        .collect();
    format!(
        "$__ada_exts = @({}); @(Get-ChildItem -LiteralPath '.' -Recurse -File -ErrorAction SilentlyContinue | Where-Object {{ $__rel = $_.FullName.Substring((Get-Location).Path.Length).TrimStart('\\\\','/'); (-not ($__rel.StartsWith('.') -or $__rel -like 'node_modules/*' -or $__rel -like 'dist/*' -or $__rel -like 'target/*')) -and ($__ada_exts -contains $_.Extension.TrimStart('.').ToLowerInvariant()) }} | Select-Object -First 1).Count -gt 0",
        exts.join(", ")
    )
}

fn cmd_output_command(output: &str) -> String {
    if output.contains(['*', '?']) {
        let prefix: Vec<&str> = output
            .split('/')
            .take_while(|part| !part.contains(['*', '?']))
            .collect();
        let base = if prefix.is_empty() {
            ".".to_owned()
        } else {
            windows_path(&prefix.join("/"))
        };
        format!("if exist \"{base}\" (dir /s /b /a-d \"{base}\" >nul 2>nul) else exit /b 1")
    } else {
        format!("if exist \"{}\" exit /b 0 else exit /b 1", windows_path(output))
    }
}

fn cmd_project_files_command(extensions: &[String]) -> String {
    let mut parts: Vec<String> = extensions
        .iter()
        .map(|ext| format!("*.{}", ext.to_ascii_lowercase()))
        .collect();
    if parts.is_empty() {
        parts.push("*".into());
    }
    let first = parts[0].clone();
    let rest = parts[1..].join(" ");
    if rest.is_empty() {
        format!("for /f \"delims=\" %%F in ('dir /s /b /a-d {first} 2^>nul') do exit /b 0")
    } else {
        format!(
            "for /f \"delims=\" %%F in ('dir /s /b /a-d /a-d {first} {rest} 2^>nul') do exit /b 0"
        )
    }
}

fn fish_output_expression(output: &str) -> String {
    if output.contains(['*', '?']) {
        let prefix: Vec<&str> = output
            .split('/')
            .take_while(|part| !part.contains(['*', '?']))
            .collect();
        let base = if prefix.is_empty() {
            ".".to_owned()
        } else {
            prefix.join("/")
        };
        format!(
            "test (count (find {} -type f 2>/dev/null)) -gt 0",
            shell_quote(&base)
        )
    } else {
        format!("test -f {}", shell_quote(output))
    }
}

fn fish_project_files_expression(extensions: &[String]) -> String {
    let names: Vec<String> = extensions
        .iter()
        .map(|ext| format!("-name {}", shell_quote(&format!("*.{ext}"))))
        .collect();
    if names.is_empty() {
        "test (count (find . -type f 2>/dev/null)) -gt 0".to_owned()
    } else {
        format!(
            "test (count (find . -type f \\( {} \\) ! -path './.*' ! -path './node_modules/*' ! -path './dist/*' ! -path './target/*' 2>/dev/null)) -gt 0",
            names.join(" -o ")
        )
    }
}

fn selfcheck_header(contract: &AcceptanceContract, env: &crate::prompt_env::PromptEnvironment, plan: &crate::prompt_env::ScriptPlan) -> String {
    let sandbox = crate::prompt_env::sandbox_text(env);
    format!(
        "# Generated by ADA pipeline for phase {} ({}).\n# Runs the project-local deterministic checks in the detected shell and prints failures with paths and values.\n# Checks that need the pipeline gate sandbox ({}) or the bundled renderer are marked NOT RUN below; a required check that did not run fails this script.\n",
        contract.phase,
        plan.selfcheck_name(),
        sandbox
    )
}

fn posix_selfcheck(
    contract: &AcceptanceContract,
    env: &crate::prompt_env::PromptEnvironment,
    plan: &crate::prompt_env::ScriptPlan,
    shell: crate::runtime_env::ShellKind,
) -> String {
    let shell_name = shell.command();
    let mut script = String::new();
    let program = env
        .runtime
        .shells
        .shell(shell)
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| shell_name.to_owned());
    script.push_str(&format!("#!{program}\n"));
    script.push_str(&selfcheck_header(contract, env, plan));
    script.push_str("set -u\n");
    script.push_str("status=0\n");
    script.push_str(&format!(
        "printf %s {}\n",
        shell_quote(&format!(
            "Self-check (project-local shell): the pipeline gate also runs every check inside {} with no network and an empty HOME. Required checks marked NOT RUN only run in that gate.\\n",
            crate::prompt_env::sandbox_text(env)
        ))
    ));
    script.push_str(&format!("run_check() {{\n  label=\"$1\"\n  command=\"$2\"\n  printf '\\n== %s ==\\n' \"$label\"\n  {shell_name} -c \"$command\"\n  code=$?\n  if [ \"$code\" -ne 0 ]; then\n    printf 'FAILED (%s): %s\\n' \"$code\" \"$label\"\n    printf 'ADA_CLAIM|0|%s:exit|%s|expected=exit 0|actual=exit %s\\n' \"$label\" \"$label\" \"$code\"\n    status=1\n  fi\n}}\n"));
    script.push_str(&format!("check_output() {{\n  label=\"$1\"\n  command=\"$2\"\n  printf '\\n== %s ==\\n' \"$label\"\n  if {shell_name} -c \"$command\"; then\n    printf 'present: %s\\n' \"$label\"\n  else\n    printf 'missing output: %s\\n' \"$label\"\n    printf 'ADA_CLAIM|0|output:%s|%s|expected=present|actual=missing\\n' \"$label\" \"$label\"\n    status=1\n  fi\n}}\n"));
    script.push_str("not_run() {\n  label=\"$1\"\n  detail=\"$2\"\n  required=\"$3\"\n  printf '\\n== %s ==\\n' \"$label\"\n  printf 'NOT RUN IN SELF-CHECK: %s\\n' \"$detail\"\n  if [ \"$required\" = \"1\" ]; then\n    printf 'FAILED (not run): required check %s must run in the pipeline gate sandbox.\\n' \"$label\"\n    printf 'ADA_UNKNOWN|%s|%s|value=NOT RUN\\n' \"$label\" \"$detail\"\n    status=1\n  else\n    printf 'Skipped optional check %s: it runs only in the pipeline gate sandbox.\\n' \"$label\"\n    printf 'ADA_SKIP|%s|%s|kind=optional\\n' \"$label\" \"$detail\"\n  fi\n}\n");
    for check in &contract.checks {
        if let Some(builtin) = &check.builtin {
            match builtin {
                BuiltinCheck::Outputs { outputs } => {
                    for output in outputs {
                        script.push_str(&format!(
                            "check_output {} {}\n",
                            shell_quote(output),
                            shell_quote(&output_shell_test(output))
                        ));
                    }
                }
                BuiltinCheck::ProjectFiles { extensions } => {
                    script.push_str(&format!(
                        "run_check {} {}\n",
                        shell_quote(&check.id),
                        shell_quote(&project_files_shell(extensions))
                    ));
                }
                BuiltinCheck::RenderAssets { .. } => {
                    script.push_str(&format!(
                        "not_run {} {} {}\n",
                        shell_quote(&check.id),
                        shell_quote("RenderAssets runs only in the pipeline gate with the bundled renderer."),
                        if check.required { "1" } else { "0" }
                    ));
                }
            }
        }
        if let Some(command) = &check.command {
            if command.contains("$ADA_PIPELINE_") {
                script.push_str(&format!(
                    "not_run {} {} {}\n",
                    shell_quote(&check.id),
                    shell_quote(&format!(
                        "Command needs the pipeline gate sandbox variables (ADA_PIPELINE_*): {command}"
                    )),
                    if check.required { "1" } else { "0" }
                ));
            } else {
                script.push_str(&format!(
                    "run_check {} {}\n",
                    shell_quote(&check.id),
                    shell_quote(command)
                ));
            }
        }
    }
    script.push_str("if [ \"$status\" -eq 0 ]; then printf '\\nSelf-check passed.\\n'; else printf '\\nSelf-check failed.\\n'; fi\n");
    script.push_str("exit \"$status\"\n");
    script
}

fn powershell_selfcheck(
    contract: &AcceptanceContract,
    env: &crate::prompt_env::PromptEnvironment,
    plan: &crate::prompt_env::ScriptPlan,
    shell: crate::runtime_env::ShellKind,
) -> String {
    let mut script = String::new();
    script.push_str(&format!("# {}\n", selfcheck_header(contract, env, plan).replace('\n', "\n# ")));
    script.push_str("$ErrorActionPreference = 'Stop'\n$status = 0\n");
    script.push_str(&format!(
        "Write-Output '{}'\n",
        ps_escape(&format!(
            "Self-check (project-local shell): the pipeline gate also runs every check inside {} with no network and an empty HOME. Required checks marked NOT RUN only run in that gate.",
            crate::prompt_env::sandbox_text(env)
        ))
    ));
    script.push_str(&format!(
        "function Invoke-Check {{ param([string]$Label, [string]$Command)\n  Write-Output ''\n  Write-Output ('== ' + $Label + ' ==')\n  Invoke-Expression $Command\n  if (($LASTEXITCODE -ne $null -and $LASTEXITCODE -ne 0) -or -not $?) {{ $code = if ($LASTEXITCODE -ne $null) {{ $LASTEXITCODE }} else {{ 1 }}; Write-Output ('FAILED (' + $code + '): ' + $Label); Write-Output ('ADA_CLAIM|0|' + $Label + ':exit|' + $Label + '|expected=exit 0|actual=exit ' + $code); $script:status = 1 }}\n}}\n"
    ));
    script.push_str(
        "function Test-OutputPresent { param([string]$Label, [string]$Path, [bool]$Wildcard)\n  Write-Output ''\n  Write-Output ('== ' + $Label + ' ==')\n  $ok = if ($Wildcard) { @(Get-ChildItem -LiteralPath $Path -Recurse -File -ErrorAction SilentlyContinue | Select-Object -First 1).Count -gt 0 } else { Test-Path -LiteralPath $Path -PathType Leaf }\n  if ($ok) { Write-Output ('present: ' + $Label) } else { Write-Output ('missing output: ' + $Label); Write-Output ('ADA_CLAIM|0|output:' + $Label + '|' + $Label + '|expected=present|actual=missing'); $script:status = 1 }\n}\n",
    );
    script.push_str(
        "function Write-NotRun { param([string]$Label, [string]$Detail, [bool]$Required)\n  Write-Output ''\n  Write-Output ('== ' + $Label + ' ==')\n  Write-Output ('NOT RUN IN SELF-CHECK: ' + $Detail)\n  if ($Required) { Write-Output ('FAILED (not run): required check ' + $Label + ' must run in the pipeline gate sandbox.'); Write-Output ('ADA_UNKNOWN|' + $Label + '|' + $Detail + '|value=NOT RUN'); $script:status = 1 } else { Write-Output ('Skipped optional check ' + $Label + ': it runs only in the pipeline gate sandbox.'); Write-Output ('ADA_SKIP|' + $Label + '|' + $Detail + '|kind=optional') }\n}\n",
    );
    for check in &contract.checks {
        if let Some(builtin) = &check.builtin {
            match builtin {
                BuiltinCheck::Outputs { outputs } => {
                    for output in outputs {
                        let wildcard = output.contains(['*', '?']);
                        let path = if wildcard {
                            let stop = output.find(['*', '?']).unwrap_or(0);
                            let base = output[..stop].trim_end_matches(['/', '\\']);
                            if base.is_empty() { ".".to_owned() } else { base.to_owned() }
                        } else {
                            output.clone()
                        };
                        script.push_str(&format!(
                            "Test-OutputPresent -Label '{}' -Path '{}' -Wildcard {}\n",
                            ps_escape(output),
                            ps_escape(&path),
                            if wildcard { "$true" } else { "$false" }
                        ));
                    }
                }
                BuiltinCheck::ProjectFiles { extensions } => {
                    script.push_str(&format!(
                        "Invoke-Check -Label '{}' -Command '{}'\n",
                        ps_escape(&check.id),
                        ps_escape(&ps_project_files_expression(extensions))
                    ));
                }
                BuiltinCheck::RenderAssets { .. } => {
                    script.push_str(&format!(
                        "Write-NotRun -Label '{}' -Detail '{}' -Required {}\n",
                        ps_escape(&check.id),
                        ps_escape("RenderAssets runs only in the pipeline gate with the bundled renderer."),
                        if check.required { "$true" } else { "$false" }
                    ));
                }
            }
        }
        if let Some(command) = &check.command {
            if command.contains("$ADA_PIPELINE_") {
                script.push_str(&format!(
                    "Write-NotRun -Label '{}' -Detail '{}' -Required {}\n",
                    ps_escape(&check.id),
                    ps_escape(&format!(
                        "Command needs the pipeline gate sandbox variables (ADA_PIPELINE_*): {command}"
                    )),
                    if check.required { "$true" } else { "$false" }
                ));
            } else {
                script.push_str(&format!(
                    "Invoke-Check -Label '{}' -Command '{}'\n",
                    ps_escape(&check.id),
                    ps_escape(command)
                ));
            }
        }
    }
    script.push_str("if ($status -eq 0) { Write-Output ''; Write-Output 'Self-check passed.' } else { Write-Output ''; Write-Output 'Self-check failed.' }\nexit $status\n");
    let _ = shell;
    script
}

fn cmd_selfcheck(
    contract: &AcceptanceContract,
    env: &crate::prompt_env::PromptEnvironment,
    plan: &crate::prompt_env::ScriptPlan,
) -> String {
    let mut script = String::new();
    script.push_str("@echo off\nsetlocal\nset STATUS=0\n");
    script.push_str(&format!("rem {}\n", selfcheck_header(contract, env, plan).replace('\n', "\nrem ")));
    script.push_str(&format!(
        "echo Self-check (project-local shell): the pipeline gate also runs every check inside {} with no network and an empty HOME. Required checks marked NOT RUN only run in that gate.\n",
        crate::prompt_env::sandbox_text(env)
    ));
    for check in &contract.checks {
        if let Some(builtin) = &check.builtin {
            match builtin {
                BuiltinCheck::Outputs { outputs } => {
                    for output in outputs {
                        script.push_str(&format!(
                            "call :check_output \"{}\" \"{}\"\n",
                            output,
                            cmd_output_command(output)
                        ));
                    }
                }
                BuiltinCheck::ProjectFiles { extensions } => {
                    script.push_str(&format!(
                        "call :run_check \"{}\" \"{}\"\n",
                        check.id,
                        cmd_project_files_command(extensions)
                    ));
                }
                BuiltinCheck::RenderAssets { .. } => {
                    script.push_str(&format!(
                        "call :not_run \"{}\" \"{}\" {}\n",
                        check.id,
                        "RenderAssets runs only in the pipeline gate with the bundled renderer.",
                        if check.required { "1" } else { "0" }
                    ));
                }
            }
        }
        if let Some(command) = &check.command {
            if command.contains("$ADA_PIPELINE_") {
                script.push_str(&format!(
                    "call :not_run \"{}\" \"{}\" {}\n",
                    check.id,
                    format!("Command needs the pipeline gate sandbox variables (ADA_PIPELINE_*): {command}").replace('"', "'"),
                    if check.required { "1" } else { "0" }
                ));
            } else {
                script.push_str(&format!(
                    "call :run_check \"{}\" \"{}\"\n",
                    check.id,
                    command.replace('"', "'")
                ));
            }
        }
    }
    script.push_str("if \"%STATUS%\"==\"0\" (echo. & echo Self-check passed.) else (echo. & echo Self-check failed.)\nexit /b %STATUS%\n");
    script.push_str(":run_check\nset \"LABEL=%~1\"\nset \"COMMAND=%~2\"\necho.\necho == %LABEL% ==\ncmd /C \"%COMMAND%\"\nif errorlevel 1 (\n  echo FAILED: %LABEL%\n  echo ADA_CLAIM^|0^|%LABEL%:exit^|%LABEL%^|expected=exit 0\n  set STATUS=1\n)\nexit /b 0\n");
    script.push_str(":check_output\nset \"LABEL=%~1\"\nset \"COMMAND=%~2\"\necho.\necho == %LABEL% ==\ncmd /C \"%COMMAND%\"\nif errorlevel 1 (\n  echo missing output: %LABEL%\n  echo ADA_CLAIM^|0^|output:%LABEL%^|%LABEL%^|expected=present^|actual=missing\n  set STATUS=1\n) else (\n  echo present: %LABEL%\n)\nexit /b 0\n");
    script.push_str(":not_run\nset \"LABEL=%~1\"\nset \"DETAIL=%~2\"\nset \"REQUIRED=%~3\"\necho.\necho == %LABEL% ==\necho NOT RUN IN SELF-CHECK: %DETAIL%\nif \"%REQUIRED%\"==\"1\" (\n  echo FAILED ^(not run^): required check %LABEL% must run in the pipeline gate sandbox.\n  echo ADA_UNKNOWN^|%LABEL%^|%DETAIL%^|value=NOT RUN\n  set STATUS=1\n) else (\n  echo Skipped optional check %LABEL%: it runs only in the pipeline gate sandbox.\n  echo ADA_SKIP^|%LABEL%^|%DETAIL%^|kind=optional\n)\nexit /b 0\n");
    script
}

fn fish_selfcheck(
    contract: &AcceptanceContract,
    env: &crate::prompt_env::PromptEnvironment,
    plan: &crate::prompt_env::ScriptPlan,
) -> String {
    let mut script = String::new();
    let program = env
        .runtime
        .shells
        .shell(crate::runtime_env::ShellKind::Fish)
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "fish".into());
    script.push_str(&format!("#!{program}\n"));
    script.push_str(&selfcheck_header(contract, env, plan));
    script.push_str("set -g ada_status 0\n");
    script.push_str(&format!(
        "echo '{}'\n",
        format!(
            "Self-check (project-local shell): the pipeline gate also runs every check inside {} with no network and an empty HOME. Required checks marked NOT RUN only run in that gate.",
            crate::prompt_env::sandbox_text(env)
        )
        .replace('\'', "\\'")
    ));
    script.push_str("function run_check\n  set label $argv[1]\n  set command $argv[2]\n  echo\n  echo \"== $label ==\"\n  eval $command\n  set code $status\n  if test $code -ne 0\n    echo \"FAILED ($code): $label\"\n    echo \"ADA_CLAIM|0|$label:exit|$label|expected=exit 0|actual=exit $code\"\n    set -g ada_status 1\n  end\nend\n");
    script.push_str("function check_output\n  set label $argv[1]\n  set command $argv[2]\n  echo\n  echo \"== $label ==\"\n  eval $command\n  if test $status -eq 0\n    echo \"present: $label\"\n  else\n    echo \"missing output: $label\"\n    echo \"ADA_CLAIM|0|output:$label|$label|expected=present|actual=missing\"\n    set -g ada_status 1\n  end\nend\n");
    script.push_str("function not_run\n  set label $argv[1]\n  set detail $argv[2]\n  set required $argv[3]\n  echo\n  echo \"== $label ==\"\n  echo \"NOT RUN IN SELF-CHECK: $detail\"\n  if test \"$required\" = \"1\"\n    echo \"FAILED (not run): required check $label must run in the pipeline gate sandbox.\"\n    echo \"ADA_UNKNOWN|$label|$detail|value=NOT RUN\"\n    set -g ada_status 1\n  else\n    echo \"Skipped optional check $label: it runs only in the pipeline gate sandbox.\"\n    echo \"ADA_SKIP|$label|$detail|kind=optional\"\n  end\nend\n");
    for check in &contract.checks {
        if let Some(builtin) = &check.builtin {
            match builtin {
                BuiltinCheck::Outputs { outputs } => {
                    for output in outputs {
                        script.push_str(&format!(
                            "check_output {} {}\n",
                            shell_quote(output),
                            shell_quote(&fish_output_expression(output))
                        ));
                    }
                }
                BuiltinCheck::ProjectFiles { extensions } => {
                    script.push_str(&format!(
                        "run_check {} {}\n",
                        shell_quote(&check.id),
                        shell_quote(&fish_project_files_expression(extensions))
                    ));
                }
                BuiltinCheck::RenderAssets { .. } => {
                    script.push_str(&format!(
                        "not_run {} {} {}\n",
                        shell_quote(&check.id),
                        shell_quote("RenderAssets runs only in the pipeline gate with the bundled renderer."),
                        if check.required { "1" } else { "0" }
                    ));
                }
            }
        }
        if let Some(command) = &check.command {
            if command.contains("$ADA_PIPELINE_") {
                script.push_str(&format!(
                    "not_run {} {} {}\n",
                    shell_quote(&check.id),
                    shell_quote(&format!(
                        "Command needs the pipeline gate sandbox variables (ADA_PIPELINE_*): {command}"
                    )),
                    if check.required { "1" } else { "0" }
                ));
            } else {
                script.push_str(&format!(
                    "run_check {} {}\n",
                    shell_quote(&check.id),
                    shell_quote(command)
                ));
            }
        }
    }
    script.push_str("if test $ada_status -eq 0\n  echo\n  echo Self-check passed.\nelse\n  echo\n  echo Self-check failed.\nend\nexit $ada_status\n");
    script
}

/// Generates the project-local self-check script for the current runtime. Prefer
/// [`selfcheck_script_with_env`] when an explicit task environment is available.
pub fn selfcheck_script(contract: &AcceptanceContract) -> String {
    let env = crate::prompt_env::PromptEnvironment::from_current(".");
    selfcheck_script_with_env(contract, &env)
}

/// Shell-native self-check script (POSIX `.sh`, PowerShell `.ps1`, cmd `.cmd`, fish `.fish`, or an
/// honest unavailable declaration when no executable shell exists). Same check ids, NOT RUN
/// semantics and ADA_CLAIM/ADA_UNKNOWN/ADA_SKIP markers across shells.
pub fn selfcheck_script_with_env(
    contract: &AcceptanceContract,
    env: &crate::prompt_env::PromptEnvironment,
) -> String {
    let plan = env.script_plan();
    match plan.shell {
        Some(
            shell @ (crate::runtime_env::ShellKind::Sh
            | crate::runtime_env::ShellKind::Bash
            | crate::runtime_env::ShellKind::Zsh),
        ) => posix_selfcheck(contract, env, &plan, shell),
        Some(crate::runtime_env::ShellKind::Pwsh | crate::runtime_env::ShellKind::PowerShell) => {
            let shell = plan.shell.unwrap();
            powershell_selfcheck(contract, env, &plan, shell)
        }
        Some(crate::runtime_env::ShellKind::Cmd) => cmd_selfcheck(contract, env, &plan),
        Some(crate::runtime_env::ShellKind::Fish) => fish_selfcheck(contract, env, &plan),
        None => format!(
            "# No executable shell was detected in the runtime environment.\n# Self-check script `{}` cannot be generated or executed here; use the available native checks and declare required checks as NOT RUN under unknowns.\n",
            plan.selfcheck_name()
        ),
    }
}

/// Writes or refreshes the self-check script for the detected shell in the project folder.
pub fn seed_selfcheck_script(folder: &Path, contract: &AcceptanceContract) -> io::Result<()> {
    let env = crate::prompt_env::PromptEnvironment::from_current(folder);
    let plan = env.script_plan();
    let path = folder.join(plan.selfcheck_name());
    let content = selfcheck_script_with_env(contract, &env);
    let mut temp = tempfile::NamedTempFile::new_in(folder)?;
    temp.write_all(content.as_bytes())?;
    temp.flush()?;
    temp.persist(&path).map_err(|error| error.error)?;
    Ok(())
}



