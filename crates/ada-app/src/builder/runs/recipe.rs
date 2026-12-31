//! Stack/type recipes for the Builder prompt and its deterministic checks.
//!
//! The recipe model and the per-type build/test/smoke expectations are adapted from the
//! Craft Anything rebuild stacks/kinds (storytold/craft-anything, v0.6.1, dual licensed
//! MIT OR Apache-2.0). The text below is
//! ADA's own and no code was copied.
use ada_domain::ProjectKind;

use crate::pipeline::CheckKind;

/// What every recipe must do with the project's Spec and ADR when they exist.
pub const SPEC_VERIFICATION: &str = "Project spec and ADR: when docs/spec.md or docs/adr/*.md \
     exist, verify their acceptance criteria with real commands alongside these checks, cite the \
     command, file or output for each criterion, and report anything unverified under unknowns \
     instead of claiming success.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recipe {
    Web,
    Desktop,
    Game2d,
    Api,
    Video,
    Generic,
}

impl Recipe {
    /// The project kind wins when it names a blueprint type; otherwise the target, stack and
    /// request are matched by keyword so a legacy project still gets a concrete recipe.
    pub fn detect(kind: ProjectKind, target: &str, stack: Option<&str>, request: &str) -> Self {
        match kind {
            ProjectKind::Web => return Self::Web,
            ProjectKind::Desktop => return Self::Desktop,
            ProjectKind::Game2d => return Self::Game2d,
            ProjectKind::Api => return Self::Api,
            ProjectKind::Video => return Self::Video,
            ProjectKind::Legacy | ProjectKind::Reverse => {}
        }
        let haystack = format!(
            "{} {} {}",
            target,
            stack.unwrap_or_default(),
            request
        )
        .to_ascii_lowercase();
        let has = |words: &[&str]| words.iter().any(|word| haystack.contains(word));
        if has(&[
            "game2d", "game", "juego", "2d", "sprite", "level.json", "platformer",
            "arcade",
        ]) {
            return Self::Game2d;
        }
        if has(&[
            "video", "animation", "animación", "scene.html", "storyboard", "motion",
            "render",
        ]) {
            return Self::Video;
        }
        if has(&[
            "api", "rest", "endpoint", "server", "servidor", "http", "graphql",
            "backend",
        ]) {
            return Self::Api;
        }
        if has(&[
            "desktop", "native", "nativa", "tauri", "electron", "gpui", "gtk", "qt",
            "window", "ventana",
        ]) {
            return Self::Desktop;
        }
        if has(&[
            "web", "website", "sitio", "html", "css", "browser", "navegador", "landing",
            "react", "vue", "svelte",
        ]) {
            return Self::Web;
        }
        Self::Generic
    }

    pub fn token(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::Desktop => "desktop",
            Self::Game2d => "game2d",
            Self::Api => "api",
            Self::Video => "video",
            Self::Generic => "generic",
        }
    }

    /// Paths (relative to the Builder workspace) that must exist for this type.
    pub fn outputs(self) -> &'static [&'static str] {
        match self {
            Self::Web => &["index.html"],
            Self::Game2d => &["level.json"],
            Self::Video => &["scene.html"],
            Self::Desktop | Self::Api | Self::Generic => &[],
        }
    }

    pub fn source_extensions(self) -> &'static [&'static str] {
        match self {
            Self::Web => &["html", "htm", "css", "js", "mjs", "ts", "tsx", "json"],
            Self::Desktop => &[
                "rs", "ts", "tsx", "js", "py", "go", "c", "cpp", "cs", "json", "html",
            ],
            Self::Game2d => &["json", "js", "ts", "png", "svg", "html"],
            Self::Api => &["rs", "ts", "js", "py", "go", "java", "json", "yaml", "yml"],
            Self::Video => &["html", "css", "js", "png", "svg", "webp", "json"],
            Self::Generic => &[
                "rs", "ts", "tsx", "js", "py", "go", "c", "cpp", "cs", "html", "css",
                "json",
            ],
        }
    }

    pub fn verify_kind(self) -> CheckKind {
        match self {
            Self::Web | Self::Api => CheckKind::Smoke,
            Self::Desktop => CheckKind::Build,
            Self::Game2d | Self::Video | Self::Generic => CheckKind::SelfTest,
        }
    }

    /// Optional web accessibility claims are only defined for the web recipe.
    pub fn supports_web_accessibility(self) -> bool {
        matches!(self, Self::Web)
    }

    pub fn prompt(self, env: &crate::prompt_env::PromptEnvironment) -> String {
        let plan = env.script_plan();
        let verify = plan.verify_name();
        let tests = plan.tests_name();
        let stop_instance = if matches!(
            plan.shell,
            Some(
                crate::runtime_env::ShellKind::Sh
                    | crate::runtime_env::ShellKind::Bash
                    | crate::runtime_env::ShellKind::Zsh
            )
        ) {
            "and stops the instance in a trap before exit"
        } else {
            "and stops the instance before exit"
        };
        let offline = if env.runtime.sandbox.available {
            format!(
                "checks run offline inside {} with an empty HOME",
                crate::prompt_env::sandbox_text(env)
            )
        } else {
            "no sandbox backend is available here, so confined checks cannot run and must be reported under unknowns"
                .to_owned()
        };
        let skip_line = format!(
            "Test: put automated checks in {tests} (script syntax, local links/assets, route or component checks, or the stack's test command); when there are no tests to run, print `ADA_SKIP|tests|no tests ran|kind=tests|noTestsRan=1` instead of a blind pass. A skipped check is reported and never counted as a failure or a pass."
        );
        match self {
            Self::Web => {
                format!(
                    "Type: web (site or web app).\n\
                     Build: use the chosen web stack inside the workspace, or keep a static site \
                     build-free; install or vendor dependencies inside the workspace because {offline}.\n\
                     {skip_line}\n\
                     Smoke: create {verify} that runs the build if the stack needs one, verifies \
                     index.html and its local assets/routes, and exits non-zero on failure. Do not \
                     leave a dev server or watcher running.\n\
                     Accessibility (optional, independent from the base checks): when \
                     `.ada/acceptance.json` enables `webAccessibility`, declare `lang` on `<html>`, \
                     give every `<img>` an `alt` and every interactive control an accessible name \
                     (text, label, aria-label or title). Print independent claims as \
                     `ADA_CLAIM|1|a11y-id|text|kind=accessibility|expected=...|actual=...` (use 0 when \
                     failing, `kind=language` for the document language) and use \
                     `ADA_SKIP|id|reason|kind=accessibility` for an optional claim that is not \
                     enabled; these claims never replace the base build, test and smoke criteria.\n\
                     Expected outputs: index.html at the workspace root and the site's source files."
                )
            }
            Self::Desktop => {
                format!(
                    "Type: desktop (native app).\n\
                     Build: use the selected desktop stack inside the workspace (Rust/Cargo, Tauri, \
                     Electron, Python, C++, etc.); create {verify} that performs the real \
                     build offline without a display.\n\
                     Test: add {tests} with unit or logic tests that run without a display.\n\
                     Smoke: {verify} must confirm the built binary/app artifact exists (and \
                     starts in a headless/self-check mode when the stack supports one), then clean up \
                     every process it started. Never leave an app window or watcher open.\n\
                     Expected outputs: source files, the build artifact inside the workspace, and \
                     {verify}."
                )
            }
            Self::Game2d => {
                let mut text = format!(
                    "Type: game2d.\n\
                     Build: target the ADA Game JSON format (level.json) or the chosen 2D engine \
                     inside the workspace; keep sprites, audio and backgrounds next to the level with \
                     their notices.\n\
                     Test: {tests} validates level JSON, rules and assets offline.\n\
                     Smoke: {verify} confirms level.json loads/exports (with the bundled \
                     ada-game export when available, or a local validator) and exits non-zero on \
                     failure. Never open a game window or leave a process running.\n\
                     Expected outputs: level.json (ADA Game JSON), its assets and any source files."
                );
                if let Some(assets) = crate::prompt_env::game_asset_workspace_block(env) {
                    text.push_str("\n\n");
                    text.push_str(&assets);
                }
                text
            }
            Self::Api => {
                format!(
                    "Type: api.\n\
                     Build: implement the service inside the workspace; create {verify} that \
                     starts a local instance (127.0.0.1, ephemeral port), sends a real smoke request, \
                     checks the response, {stop_instance}.\n\
                     Test: {tests} runs unit/integration tests offline without leaving servers.\n\
                     Smoke: no server or daemon may survive {verify}; no dev server or watcher \
                     may be left running.\n\
                     Expected outputs: source files, manifests and {verify}."
                )
            }
            Self::Video => {
                format!(
                    "Type: video.\n\
                     Build: build scene.html for the HTML composition (signal window.__ready and \
                     implement window.__setFrame(n)); put every artwork/audio asset inside the \
                     workspace.\n\
                     Test: {tests} validates the composition, timing and local asset references \
                     offline.\n\
                     Smoke: {verify} verifies scene.html and its references (or renders a sample \
                     frame with the bundled ada-render when available) and exits non-zero on failure; \
                     never leave a process running.\n\
                     Expected outputs: scene.html, the assets it references and render.txt when the \
                     composition uses a frame count and frame rate."
                )
            }
            Self::Generic => {
                format!(
                    "Type: unspecified stack.\n\
                     Build: use the stack named in the request and keep all source, manifests and \
                     dependencies inside the workspace; create {verify} that performs the real \
                     build offline.\n\
                     Test: add {tests} for the automated tests that apply offline.\n\
                     Smoke: {verify} verifies the runnable output and exits non-zero on failure; \
                     stop any process it started and never leave dev servers or watchers behind.\n\
                     Expected outputs: source files, the runnable output inside the workspace and \
                     {verify}."
                )
            }
        }
    }
}

