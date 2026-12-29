//! App blueprints and durable progression through ordinary project tasks.
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ada_domain::{OrchestratorEffort, Project, ProjectId, ProjectKind, Task, TaskId, TaskState};
use ada_store::{PipelineRecord, Store, StoreError, redact::redact_text};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::commands::{CommandError, Env, Outcome, TaskCreate, load_project, prepare_task};
use crate::platform::dirs::TargetOs;
use crate::platform::sandbox::{self, ProfileKind, SandboxBackend, SandboxSpec};
use crate::render::{PIPELINE_POSTER, PIPELINE_SCENE, PIPELINE_TEASER};

mod acceptance;
pub use acceptance::*;

#[path = "runtime_limits.rs"]
pub(crate) mod runtime_limits;

pub const START: &str = "pipeline.start";
pub const ADVANCE: &str = "pipeline.advance";
/// On-demand self-check command/host event: runs the real sandbox acceptance oracle for the
/// current phase of a run and returns the structured [`AcceptanceReport`].
pub const SELF_CHECK_COMMAND: &str = "pipeline.selfcheck";
pub const SELF_CHECK_EVENT: &str = "pipeline.selfcheck";

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SelfCheckRequest {
    pub run_id: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Start {
    pub project_id: ProjectId,
    #[serde(default)]
    pub fresh: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Advance {
    pub run_id: String,
    pub ok: bool,
    #[serde(default)]
    pub error: Option<String>,
    /// The Plan view includes the task it is confirming, so a stale click cannot affect a later phase.
    pub task_id: TaskId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PipelineRun {
    pub id: String,
    pub project_id: ProjectId,
    pub kind: ProjectKind,
    // Unversioned runs predate all numbered blueprints.
    #[serde(default)]
    pub version: u32,
    pub stages: Vec<StageRun>,
    pub status: RunStatus,
    #[serde(skip)]
    revision: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StageRun {
    pub id: String,
    pub title: String,
    pub task_id: Option<TaskId>,
    pub gate: Option<String>,
    pub output: String,
    #[serde(default)]
    pub produces: Vec<String>,
    pub status: StageStatus,
    pub result: Option<GateResult>,
    pub error: Option<String>,
    pub corrections: u8,
    #[serde(default)]
    correction_pending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acceptance: Option<AcceptanceReport>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunStatus {
    Running,
    Failed,
    Done,
    Abandoned,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StageStatus {
    Pending,
    Working,
    Confirm,
    Checking,
    Interrupted,
    Failed,
    Passed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GateResult {
    pub ok: bool,
    pub exit_code: Option<i32>,
    pub output: String,
    pub error: Option<String>,
}

struct Phase {
    id: &'static str,
    title: &'static str,
    assignment: &'static str,
    output: &'static str,
    gate: Option<&'static str>,
    produces: &'static [&'static str],
}

impl Phase {
    const fn produces(mut self, paths: &'static [&'static str]) -> Self {
        self.produces = paths;
        self
    }
}

const fn phase(
    id: &'static str,
    title: &'static str,
    assignment: &'static str,
    output: &'static str,
    gate: Option<&'static str>,
) -> Phase {
    Phase {
        id,
        title,
        assignment,
        output,
        gate,
        produces: &[],
    }
}

const BRIEF: Phase = phase(
    "brief",
    "Brief",
    "Clarify the audience, scope, inputs, deliverables and acceptance criteria. Ask the user about choices that materially affect the result and write the agreed brief to brief.md.",
    "brief.md",
    None,
);
const SPEC: Phase = phase(
    "spec",
    "Specification",
    "Read brief.md. Write the implementation plan, key user flows, asset requirements and acceptance checks to spec.md. Settle unresolved stack choices with the user.",
    "spec.md",
    None,
);
const VERIFY_SCRIPT: &str = "sh .ada-verify.sh";
const WEB_VERIFY_TEMPLATE: &str = include_str!("pipeline/web-verify.sh");
const PACKAGE: &str = "test -d dist && test -n \"$(find dist -type f -print -quit)\"";

const WEB: [Phase; 7] = [
    BRIEF.produces(&["brief.md"]),
    SPEC.produces(&["spec.md"]),
    phase(
        "scaffold",
        "Scaffold",
        "Set up the chosen web stack and install its dependencies in the project. Extend the existing .ada-verify.sh as needed to build and smoke-test the local site, cleaning up any server it starts.",
        "Web project skeleton",
        Some("sh -n .ada-verify.sh"),
    ).produces(&[".ada-verify.sh"]),
    phase(
        "implement",
        "Implementation",
        "Build the pages, interactions and any backend specified in spec.md. Use Builder if it fits the project.",
        "Working website",
        None,
    ),
    phase(
        "assets",
        "Assets",
        "Create scene.html for the poster and three-second teaser. Signal window.__ready and implement window.__setFrame(n) for frames 0 through 89 at 30 fps. Reference assets/poster.png and assets/teaser.webm in the site. ADA renders both files when this task finishes.",
        "Optimized web assets",
        None,
    ).produces(&[PIPELINE_SCENE, PIPELINE_POSTER, PIPELINE_TEASER]),
    phase(
        "verify",
        "Verification",
        "Review the acceptance criteria and ensure .ada-verify.sh builds and smoke-tests the actual local site.",
        "Build and local smoke check",
        Some(VERIFY_SCRIPT),
    ),
    phase(
        "package",
        "Package",
        "Prepare the deployable site in dist/ with local serving instructions and any required runtime dependencies documented.",
        "dist/",
        Some(PACKAGE),
    ).produces(&["dist/**/*"]),
];

const DESKTOP: [Phase; 7] = [
    BRIEF,
    SPEC,
    phase(
        "scaffold",
        "Scaffold",
        "Confirm the desktop stack and target platform with the user. Set up the host and UI, install dependencies in the project, and write .ada-verify.sh for a native build of the selected stack.",
        "Desktop host and UI skeleton",
        Some("sh -n .ada-verify.sh"),
    ),
    phase(
        "implement",
        "Implementation",
        "Implement the desktop UI and host behavior from spec.md. Use the existing Builder where it fits the chosen stack.",
        "Working desktop app",
        None,
    ),
    phase(
        "assets",
        "Assets",
        "Create the app icons and any imagery needed for the UI and packaging. Use Generate for imagery and add screenshots when available.",
        "Icons and screenshots",
        None,
    ),
    phase(
        "verify",
        "Verification",
        "Check the acceptance criteria and ensure .ada-verify.sh builds the native app.",
        "Native build",
        Some(VERIFY_SCRIPT),
    ),
    phase(
        "package",
        "Package",
        "Package the app for the platform agreed with the user and put the finished package into dist/.",
        "dist/",
        Some(PACKAGE),
    ),
];

const GAME: [Phase; 7] = [
    BRIEF,
    SPEC,
    phase(
        "scaffold",
        "Scaffold",
        "Set up a project for the ADA Game JSON format. Establish the level layout and where the art will live.",
        "Game project skeleton",
        None,
    ),
    phase(
        "implement",
        "Implementation",
        "Implement level.json with the player, walls, collectibles and exit using the ada-game format. Design the level around the runtime's existing rules.",
        "level.json",
        Some("test -s level.json"),
    ),
    phase(
        "assets",
        "Assets",
        "Use Generate and ComfyUI where available for sprites, backgrounds and cover art. Store them alongside the level and include the applicable asset notices.",
        "Game artwork",
        None,
    ),
    phase(
        "verify",
        "Verification",
        "Review the level against spec.md and check that ada-game can load it. The export check validates the level without opening a game window.",
        "Validated level.json",
        Some(r#""$ADA_PIPELINE_GAME" --export "$ADA_PIPELINE_SCRATCH" level.json"#),
    ),
    phase(
        "package",
        "Package",
        "Prepare the game artwork and any additional notices in dist/. The gate exports the playable level with ada-game.",
        "Standalone game in dist/",
        Some(
            r#"if [ -e dist/ada-game ]; then test -x dist/ada-game && cmp -s level.json dist/level.json && test -s dist/README.md; else "$ADA_PIPELINE_GAME" --export dist level.json; fi"#,
        ),
    ),
];

const API: [Phase; 7] = [
    BRIEF,
    SPEC,
    phase(
        "scaffold",
        "Scaffold",
        "Set up the API stack, install its dependencies in the project, and write .ada-verify.sh to start a local instance, issue a smoke request and stop the server.",
        "API project skeleton",
        Some("sh -n .ada-verify.sh"),
    ),
    phase(
        "implement",
        "Implementation",
        "Implement the endpoints, models and validation in spec.md. Include errors and any required access controls.",
        "Working API",
        None,
    ),
    phase(
        "assets",
        "Assets",
        "Review whether the API needs static assets. Record the decision and keep requests and responses documented.",
        "API documentation",
        None,
    ),
    phase(
        "verify",
        "Verification",
        "Check the acceptance criteria and ensure .ada-verify.sh sends a smoke request to the actual local API.",
        "Successful smoke request",
        Some(VERIFY_SCRIPT),
    ),
    phase(
        "package",
        "Package",
        "Put the runnable service binary or entry point and its README in dist/. Include the configuration and run instructions.",
        "dist/ with a runnable service and README",
        Some(
            r#"test -s dist/README.md && test -n "$(find dist -type f ! -name README.md -print -quit)""#,
        ),
    ),
];

const VIDEO_PACKAGE: &str = r#"
if [ -s dist/render.webm ]; then exit 0; fi
{
    read -r frames && read -r fps
} < render.txt || exit 1
case "$frames:$fps" in *[!0-9:]*|:*|*:) exit 1;; esac
"$ADA_PIPELINE_RENDER" scene.html "$ADA_PIPELINE_SCRATCH" --frames "$frames" --fps "$fps" &&
mkdir -p dist && test ! -e dist/frames && mv -T "$ADA_PIPELINE_SCRATCH" dist/frames
"#;

const VIDEO: [Phase; 7] = [
    BRIEF,
    SPEC,
    phase(
        "scaffold",
        "Scaffold",
        "Set up the storyboard, shot timing and assets folders for the HTML composition.",
        "Storyboard and composition skeleton",
        None,
    ),
    phase(
        "implement",
        "Implementation",
        "Build scene.html. Signal window.__ready and implement window.__setFrame(n) so ada-render can step through the composition.",
        "scene.html",
        Some("test -s scene.html"),
    ),
    phase(
        "assets",
        "Assets",
        "Create the artwork with Generate and ComfyUI. Include user-supplied audio if the brief calls for it.",
        "Composition assets",
        None,
    ),
    phase(
        "verify",
        "Verification",
        "Check the composition against the storyboard and confirm its images load. The gate renders a sample frame with ada-render.",
        "Sample PNG render",
        Some(
            r#""$ADA_PIPELINE_RENDER" scene.html "$ADA_PIPELINE_SCRATCH" --frames 1 && test -s "$ADA_PIPELINE_SCRATCH/frame-0001.png""#,
        ),
    ),
    phase(
        "package",
        "Package",
        "Write the agreed frame count and frame rate on separate lines in render.txt. The gate writes the PNG sequence to dist/frames. If the user exported a WebM with ADA Render, use dist/render.webm instead.",
        "PNG sequence or WebM in dist/",
        Some(VIDEO_PACKAGE),
    ),
];

struct Blueprint {
    version: u32,
    phases: &'static [Phase],
}

fn blueprint(kind: ProjectKind) -> Option<Blueprint> {
    // Bump the corresponding version whenever changing a blueprint.
    let (version, phases): (u32, &[Phase]) = match kind {
        ProjectKind::Web => (3, &WEB),
        ProjectKind::Desktop => (1, &DESKTOP),
        ProjectKind::Game2d => (1, &GAME),
        ProjectKind::Api => (1, &API),
        ProjectKind::Video => (1, &VIDEO),
        ProjectKind::Legacy | ProjectKind::Reverse => return None,
    };
    Some(Blueprint { version, phases })
}

impl PipelineRun {
    fn from_record(record: PipelineRecord) -> Option<Self> {
        let mut run: Self = match serde_json::from_value(record.body) {
            Ok(run) => run,
            Err(error) => {
                eprintln!(
                    "ADA: skipping unreadable pipeline run {}: {error}",
                    record.id
                );
                return None;
            }
        };
        if run.id != record.id || run.project_id != record.project_id {
            eprintln!(
                "ADA: skipping pipeline run {}: stored identifiers disagree",
                record.id
            );
            return None;
        }
        run.revision = record.revision;
        Some(run)
    }

    fn check_blueprint(&mut self, store: &Store) -> Result<(), StoreError> {
        let expected = blueprint(self.kind).map(|blueprint| blueprint.version);
        if self.status != RunStatus::Abandoned && expected != Some(self.version) {
            self.status = RunStatus::Abandoned;
            self.save(store, false, None)?;
            let expected =
                expected.map_or_else(|| "unavailable".into(), |version| version.to_string());
            eprintln!(
                "ADA: pipeline run {} abandoned: stored blueprint version {}, current version {expected}. Start a new run to continue.",
                self.id, self.version,
            );
        }
        Ok(())
    }

    pub fn current(&self) -> Option<&StageRun> {
        self.current_index().map(|index| &self.stages[index])
    }

    fn current_index(&self) -> Option<usize> {
        self.stages
            .iter()
            .position(|stage| stage.status != StageStatus::Passed)
    }

    fn save(&mut self, store: &Store, new: bool, task: Option<&Task>) -> Result<(), StoreError> {
        store.pipelines().write(
            &PipelineRecord {
                id: self.id.clone(),
                project_id: self.project_id.clone(),
                active: self.status == RunStatus::Running,
                revision: self.revision,
                body: serde_json::to_value(&*self).map_err(StoreError::from)?,
            },
            new,
            task,
        )?;
        if !new {
            self.revision += 1;
        }
        Ok(())
    }

    fn outcome(&self, action: &'static str) -> Outcome {
        Outcome {
            action,
            id: self.id.clone(),
            label: self.kind.to_string(),
            project_id: Some(self.project_id.to_string()),
            created_folder: None,
            path: None,
        }
    }

    fn open_stage(
        &mut self,
        store: &Store,
        env: &Env<'_>,
        project: &Project,
        index: usize,
        correction: bool,
        new: bool,
    ) -> Result<(), CommandError> {
        let phase = blueprint(self.kind)
            .and_then(|blueprint| blueprint.phases.get(index))
            .ok_or_else(|| rejected("The project has no blueprint for this phase."))?;
        let folder = Path::new(&project.folder);
        let task_env = crate::prompt_env::PromptEnvironment::from_current(folder);
        let config = AcceptanceConfig::load(folder);
        let produces = acceptance::localize_produces(
            &phase.produces.iter().map(|path| (*path).to_string()).collect::<Vec<_>>(),
            &task_env,
        );
        let contract = acceptance::build_contract(
            project,
            phase.id,
            phase.title,
            phase.output,
            phase.gate,
            &produces,
            folder,
            &config,
        );
        if let Err(error) = acceptance::seed_selfcheck_script(folder, &contract) {
            eprintln!(
                "ADA: could not write {} for phase {}: {error}",
                contract_prompt_selfcheck_name(&task_env),
                phase.id
            );
        }
        let previous = self.stages[..index]
            .iter()
            .map(|stage| stage.output.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let previous_acceptance = self.stages[index].acceptance.clone();
        let stage = &mut self.stages[index];
        let assignment = acceptance::localize_assignment(phase.assignment, &task_env);
        let mut request = format!(
            "Project: {} ({})\n\nProject brief:\n{}\n\nPhase: {}\n{}\n\nExpected output: {}",
            project.name, project.kind, project.brief, phase.title, assignment, phase.output,
        );
        request.push_str(&acceptance::contract_prompt(&contract, &task_env));
        request.push_str("\nRead the project files you need. Do not attach or read whole task exports. Use short excerpts if you need prior decisions because the model has a limited context window.");
        if !previous.is_empty() {
            request.push_str(&format!(
                "\nPrevious outputs: {previous}. Work in the existing project folder."
            ));
        }
        if let Some(gate) = &stage.gate {
            let localized = acceptance::localize_gate(gate, &task_env)
                .unwrap_or_else(|| gate.clone());
            request.push_str(&format!("\nAcceptance command: {localized}"));
            let plan = task_env.script_plan();
            if localized == plan.verify.command || gate == VERIFY_SCRIPT {
                request.push_str(&format!("\n{}", verify_env_text(&task_env)));
            }
        }
        if correction {
            if let Some(report) = &previous_acceptance {
                request.push_str("\n\n");
                request.push_str(&report.refinement_feedback(stage.error.as_deref(), &task_env));
            } else if let Some(error) = stage
                .error
                .as_ref()
                .or_else(|| stage.result.as_ref()?.error.as_ref())
            {
                request.push_str(&format!("\n\nCorrect this failure:\n{error}"));
            }
            if let Some(result) = &stage.result
                && !result.output.is_empty()
            {
                request.push_str(&format!("\n\nPrevious check output:\n{}", result.output));
            } else if previous_acceptance.is_some()
                && let Some(error) = &stage.error
            {
                request.push_str(&format!("\n\nPrevious failure message:\n{error}"));
            }
        }
        stage.acceptance = if correction {
            previous_acceptance
        } else {
            None
        };
        let settings = crate::settings::load(store)?;
        let mut task = prepare_task(
            store,
            env,
            project,
            TaskCreate {
                project_id: project.id.clone(),
                title: phase.title.into(),
                request,
                provider: None,
                model: String::new(),
                permission_mode: crate::settings::permission_default(&settings.doc),
                confirm_auto: true,
                in_work: false,
                pinned: false,
                archived: false,
                goal: None,
            },
        )?;
        if project.provider.as_str() == "local" {
            if let Some(previous_id) = &stage.task_id {
                task.orchestrator_effort = store
                    .tasks()
                    .get(previous_id)?
                    .and_then(|previous| previous.orchestrator_effort);
            }
            if task.orchestrator_effort.is_none()
                && project.orchestrator_effort == OrchestratorEffort::Default
            {
                task.orchestrator_effort = Some(OrchestratorEffort::Low);
            }
        }
        stage.task_id = Some(task.id.clone());
        stage.status = StageStatus::Working;
        stage.error = None;
        stage.correction_pending = correction;
        self.status = RunStatus::Running;
        self.save(store, new, Some(&task))?;
        Ok(())
    }
}

fn rejected(message: &str) -> CommandError {
    CommandError::Rejected(message.into())
}

fn contract_prompt_selfcheck_name(env: &crate::prompt_env::PromptEnvironment) -> String {
    env.script_plan().selfcheck_name().to_owned()
}

fn verify_env_text(env: &crate::prompt_env::PromptEnvironment) -> String {
    if env.runtime.sandbox.available {
        format!(
            "The verification gate runs inside {} without external network access and with an empty HOME. Install dependencies during Scaffold and make them available inside the project. The gate must use those installed dependencies.",
            crate::prompt_env::sandbox_text(env)
        )
    } else {
        format!(
            "No sandbox backend is available here ({}), so the verification gate cannot run confined checks; declare every unexecuted check under unknowns instead of claiming it passed.",
            crate::prompt_env::sandbox_text(env)
        )
    }
}

fn limits_segment(value: &str) -> String {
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

fn limits_path(folder: &Path, run_id: &str, stage_id: &str) -> PathBuf {
    folder
        .join(".ada")
        .join("pipeline")
        .join(limits_segment(run_id))
        .join(format!("limits-{}.json", limits_segment(stage_id)))
}

fn load_limits(folder: &Path, run_id: &str, stage_id: &str) -> runtime_limits::RuntimeLimits {
    let state = std::fs::read(limits_path(folder, run_id, stage_id))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<runtime_limits::LoopState>(&bytes).ok())
        .unwrap_or_default();
    runtime_limits::RuntimeLimits::from_state(state)
}

fn save_limits(
    folder: &Path,
    run_id: &str,
    stage_id: &str,
    limits: &runtime_limits::RuntimeLimits,
) {
    let path = limits_path(folder, run_id, stage_id);
    let write = (|| -> io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let bytes = serde_json::to_vec_pretty(limits.state())
            .map_err(|error| io::Error::other(error.to_string()))?;
        std::fs::write(&path, bytes)
    })();
    if let Err(error) = write {
        eprintln!("ADA: could not save runtime limits {}: {error}", path.display());
    }
}

pub fn latest(store: &Store) -> Result<Vec<PipelineRun>, StoreError> {
    store
        .pipelines()
        .latest()?
        .into_iter()
        .filter_map(PipelineRun::from_record)
        .map(|mut run| {
            run.check_blueprint(store)?;
            Ok(run)
        })
        .collect()
}

fn load(store: &Store, id: &str) -> Result<PipelineRun, CommandError> {
    let mut run = store
        .pipelines()
        .get(id)?
        .and_then(PipelineRun::from_record)
        .ok_or_else(|| StoreError::NotFound {
            entity: "pipeline",
            id: id.to_owned(),
        })?;
    run.check_blueprint(store)?;
    Ok(run)
}

pub fn start(store: &Store, env: &Env<'_>, input: Start) -> Result<Outcome, CommandError> {
    let project = load_project(store, &input.project_id)?;
    let blueprint =
        blueprint(project.kind).ok_or_else(|| rejected("This project has no app pipeline."))?;
    if let Some(mut run) = store
        .pipelines()
        .latest_for_project(&project.id)?
        .and_then(PipelineRun::from_record)
    {
        run.check_blueprint(store)?;
        if run.status == RunStatus::Running {
            let index = run
                .current_index()
                .ok_or_else(|| rejected("The pipeline is complete."))?;
            let stage = &run.stages[index];
            if stage.status == StageStatus::Interrupted && !input.fresh {
                let finished = stage
                    .task_id
                    .as_ref()
                    .map(|id| store.tasks().get(id))
                    .transpose()?
                    .flatten()
                    .is_some_and(|task| task.state == TaskState::Done);
                if finished {
                    run.stages[index].status = StageStatus::Working;
                    run.save(store, false, None)?;
                } else {
                    let correction = stage.correction_pending;
                    run.open_stage(store, env, &project, index, correction, false)?;
                }
                return Ok(run.outcome(START));
            }
            return Err(rejected("The pipeline already has an active phase."));
        }
        if !input.fresh
            && run.status == RunStatus::Failed
            && let Some(index) = run.current_index()
            && run.stages[index].status == StageStatus::Failed
        {
            let config = AcceptanceConfig::load(Path::new(&project.folder));
            let stage = &run.stages[index];
            let refinable = stage.acceptance.as_ref().is_none_or(|report| report.refinable)
                && !stage
                    .error
                    .as_deref()
                    .is_some_and(acceptance::error_is_non_refinable);
            let rounds_left = stage.acceptance.as_ref().map_or(
                stage.corrections + 1 < config.max_rounds,
                |report| report.round + 1 < report.max_rounds,
            );
            if refinable && rounds_left {
                run.open_stage(store, env, &project, index, true, false)?;
                return Ok(run.outcome(START));
            }
            let reason = if !refinable {
                "the failure is not refinable"
            } else {
                "the refinement round limit was reached"
            };
            let detail = stage
                .error
                .clone()
                .unwrap_or_else(|| "Acceptance checks failed.".into());
            return Err(rejected(&format!(
                "This pipeline phase cannot start another refinement round because {reason}: {detail}"
            )));
        }
    }
    let task_env = crate::prompt_env::PromptEnvironment::from_current(Path::new(&project.folder));
    if project.kind == ProjectKind::Web {
        seed_web_verification(Path::new(&project.folder), &task_env)
            .map_err(|error| rejected(&format!("Could not create the verification script: {error}")))?;
    }
    let mut run = PipelineRun {
        id: uuid::Uuid::new_v4().to_string(),
        project_id: project.id.clone(),
        kind: project.kind,
        version: blueprint.version,
        stages: blueprint
            .phases
            .iter()
            .map(|phase| StageRun {
                id: phase.id.into(),
                title: phase.title.into(),
                task_id: None,
                gate: phase
                    .gate
                    .and_then(|gate| acceptance::localize_gate(gate, &task_env)),
                output: phase.output.into(),
                produces: acceptance::localize_produces(
                    &phase.produces.iter().map(|path| (*path).to_string()).collect::<Vec<_>>(),
                    &task_env,
                ),
                status: StageStatus::Pending,
                result: None,
                error: None,
                corrections: 0,
                correction_pending: false,
                acceptance: None,
            })
            .collect(),
        status: RunStatus::Running,
        revision: 0,
    };
    run.open_stage(store, env, &project, 0, false, true)?;
    Ok(run.outcome(START))
}

fn seed_web_verification(
    folder: &Path,
    env: &crate::prompt_env::PromptEnvironment,
) -> io::Result<()> {
    let plan = env.script_plan();
    let script = folder.join(plan.verify_name());
    match script.symlink_metadata() {
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let content = if !plan.available {
        "# No executable shell was detected in the runtime environment.\n# The web verification template cannot be generated or executed here; declare that limitation under unknowns.\n".to_owned()
    } else if matches!(
        plan.shell,
        Some(
            crate::runtime_env::ShellKind::Sh
                | crate::runtime_env::ShellKind::Bash
                | crate::runtime_env::ShellKind::Zsh
        )
    ) && (env.runtime.tools.has("python") || env.runtime.tools.has("python3"))
    {
        WEB_VERIFY_TEMPLATE.to_owned()
    } else {
        let message = "The web verification template requires a detected POSIX shell and Python in the runtime environment; unavailable here. Report unexecuted checks under unknowns.";
        match plan.shell {
            Some(crate::runtime_env::ShellKind::Pwsh | crate::runtime_env::ShellKind::PowerShell) => {
                format!("Write-Error '{}'; exit 1\n", message)
            }
            Some(crate::runtime_env::ShellKind::Cmd) => {
                format!("@echo off\r\necho {} 1>&2\r\nexit /b 1\r\n", message)
            }
            Some(crate::runtime_env::ShellKind::Fish) => {
                format!("#!/usr/bin/env fish\necho '{}' >&2\nexit 1\n", message)
            }
            _ => format!("#!/bin/sh\necho '{}' >&2\nexit 1\n", message),
        }
    };
    // Publish the complete template without overwriting a script already written in the project.
    let mut template = tempfile::NamedTempFile::new_in(folder)?;
    template.write_all(content.as_bytes())?;
    match template.persist_noclobber(script) {
        Ok(_) => Ok(()),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error.error),
    }
}

pub fn advance(store: &Store, env: &Env<'_>, input: Advance) -> Result<Outcome, CommandError> {
    let run = load(store, &input.run_id)?;
    if run.status != RunStatus::Running
        || !run.current().is_some_and(|stage| {
            stage.status == StageStatus::Confirm && stage.task_id.as_ref() == Some(&input.task_id)
        })
    {
        return Err(rejected("This phase is not waiting for confirmation."));
    }
    let result = GateResult {
        ok: input.ok,
        exit_code: None,
        output: String::new(),
        error: (!input.ok).then(|| {
            input
                .error
                .filter(|error| !error.trim().is_empty())
                .unwrap_or_else(|| "The phase was rejected.".into())
        }),
    };
    settle(store, env, run, result, false)
}

fn project_file_exists(root: &Path, output: &str) -> bool {
    let path = Path::new(output);
    if path
        .components()
        .any(|part| !matches!(part, std::path::Component::Normal(_)))
    {
        return false;
    }
    let is_project_file = |path: &Path| {
        path.canonicalize()
            .is_ok_and(|path| path.starts_with(root) && path.is_file())
    };
    if !output.contains(['*', '?']) {
        return is_project_file(&root.join(path));
    }
    let prefix: PathBuf = output
        .split('/')
        .take_while(|part| !part.contains(['*', '?']))
        .collect();
    let start = root.join(prefix);
    if !start
        .canonicalize()
        .is_ok_and(|path| path.starts_with(root))
    {
        return false;
    }
    walkdir::WalkDir::new(start)
        .follow_root_links(false)
        .into_iter()
        .filter_map(Result::ok)
        .any(|entry| {
            entry.file_type().is_file()
                && entry.path().strip_prefix(root).is_ok_and(|relative| {
                    crate::tools::glob_match(output, &relative.to_string_lossy())
                })
                && is_project_file(entry.path())
        })
}

fn missing_output(folder: &Path, outputs: &[String]) -> Option<String> {
    if outputs.is_empty() {
        return None;
    }
    let root = folder.canonicalize().ok();
    outputs.iter().find_map(|output| {
        (!root
            .as_deref()
            .is_some_and(|root| project_file_exists(root, output)))
        .then(|| format!("missing output: {output}"))
    })
}

fn settle(
    store: &Store,
    env: &Env<'_>,
    mut run: PipelineRun,
    mut result: GateResult,
    auto_refine: bool,
) -> Result<Outcome, CommandError> {
    let index = run
        .current_index()
        .ok_or_else(|| rejected("The pipeline is complete."))?;
    let project = load_project(store, &run.project_id)?;
    let config = AcceptanceConfig::load(Path::new(&project.folder));
    let limits_folder = PathBuf::from(&project.folder);
    let limits_run = run.id.clone();
    let limits_stage = run.stages[index].id.clone();
    let mut refine_now = false;
    let ok;
    {
        let stage = &mut run.stages[index];
        if (result.ok || (stage.status == StageStatus::Checking && stage.gate.is_some()))
            && !stage.produces.is_empty()
        {
            if let Some(error) = missing_output(Path::new(&project.folder), &stage.produces) {
                result.ok = false;
                result.error = Some(error);
            }
        }
        if let Some(report) = &stage.acceptance
            && !report.passed
        {
            result.ok = false;
            if result.error.is_none() {
                result.error = Some(report.failure_summary());
            }
        }
        result.error = result.error.map(|error| {
            redact_text(error.trim())
                .chars()
                .take(4000)
                .collect::<String>()
        });
        stage.error = result.error.clone();
        ok = result.ok;
        stage.result = Some(result);
        if !ok {
            let report = stage.acceptance.as_ref();
            let error_text = stage.error.clone().unwrap_or_default();
            let mut refinable = report.is_none_or(|report| report.refinable)
                && !stage
                    .error
                    .as_deref()
                    .is_some_and(acceptance::error_is_non_refinable)
                && !runtime_limits::error_is_non_refinable(&error_text);
            let rounds_left = report.map_or(stage.corrections + 1 < config.max_rounds, |report| {
                report.round + 1 < report.max_rounds
            });
            let mut limit_stop: Option<runtime_limits::LimitStop> = None;
            if auto_refine && refinable && rounds_left {
                let mut limits = load_limits(&limits_folder, &limits_run, &limits_stage);
                let fingerprint = runtime_limits::project_fingerprint(&limits_folder);
                if let Err(stop) = limits.record_check(false, Some(fingerprint)) {
                    limit_stop = Some(stop);
                    refinable = false;
                }
                save_limits(&limits_folder, &limits_run, &limits_stage, &limits);
            }
            if auto_refine && refinable && rounds_left {
                refine_now = true;
            } else {
                let mut error = stage
                    .error
                    .clone()
                    .unwrap_or_else(|| "Acceptance checks failed.".into());
                if let Some(stop) = limit_stop {
                    error.push_str(&format!(" {}", stop.message));
                }
                if !refinable {
                    if !error.to_ascii_lowercase().contains("non-refinable") {
                        error.push_str(" Non-refinable failure: no refinement round was started.");
                    }
                } else if !rounds_left && !error.to_ascii_lowercase().contains("refinement limit") {
                    let max_rounds = report.map_or(config.max_rounds, |report| report.max_rounds);
                    error.push_str(&format!(
                        " Refinement limit reached: {max_rounds} of {max_rounds} rounds used."
                    ));
                }
                stage.error = Some(error.clone());
                if let Some(stored) = &mut stage.result
                    && !stored.ok
                {
                    stored.error = Some(error);
                }
                stage.status = StageStatus::Failed;
                stage.correction_pending = false;
            }
        } else {
            stage.status = StageStatus::Passed;
        }
    }
    if ok {
        let next = index + 1;
        if next < run.stages.len() {
            run.open_stage(store, env, &project, next, false, false)?;
        } else {
            run.status = RunStatus::Done;
            run.save(store, false, None)?;
        }
        return Ok(run.outcome(ADVANCE));
    }
    if refine_now {
        run.open_stage(store, env, &project, index, true, false)?;
        return Ok(run.outcome(ADVANCE));
    }
    run.status = RunStatus::Failed;
    run.save(store, false, None)?;
    Ok(run.outcome(ADVANCE))
}

/// Startup makes an abandoned chat or gate explicitly resumable. Reloads during a session do not
/// touch live attempts.
pub fn recover(store: &Store) -> Result<(), CommandError> {
    for mut run in latest(store)? {
        if run.status == RunStatus::Running
            && let Some(index) = run.current_index()
            && matches!(
                run.stages[index].status,
                StageStatus::Working | StageStatus::Checking
            )
        {
            reconcile_correction(store, &mut run.stages[index])?;
            run.stages[index].status = StageStatus::Interrupted;
            run.save(store, false, None)?;
        }
    }
    Ok(())
}

fn count_correction(stage: &mut StageRun) {
    stage.corrections += 1;
    stage.correction_pending = false;
}

// The chat.user event is written in the same transaction that sets the task Running. Check it
// when the process or the task exits before the host has persisted the live start notification.
fn reconcile_correction(store: &Store, stage: &mut StageRun) -> Result<(), StoreError> {
    if stage.correction_pending
        && let Some(task_id) = &stage.task_id
        && store
            .events()
            .list_for_task(task_id)?
            .iter()
            .any(|event| event.kind == "chat.user")
    {
        count_correction(stage);
    }
    Ok(())
}

pub fn task_started(store: &Store, run_id: &str, task_id: &TaskId) -> Result<bool, CommandError> {
    let mut run = load(store, run_id)?;
    if run.status == RunStatus::Running
        && let Some(index) = run.current_index()
    {
        let stage = &mut run.stages[index];
        if stage.status == StageStatus::Working
            && stage.task_id.as_ref() == Some(task_id)
            && stage.correction_pending
        {
            count_correction(stage);
            run.save(store, false, None)?;
            return Ok(true);
        }
    }
    Ok(false)
}

pub struct GateJob {
    run_id: String,
    revision: i64,
    folder: PathBuf,
    contract: AcceptanceContract,
    round: u8,
    unknown_policy: UnknownPolicy,
}

pub struct GateFinished {
    run_id: String,
    revision: i64,
    result: GateResult,
    report: Option<AcceptanceReport>,
}

fn contract_needs_job(contract: &AcceptanceContract) -> bool {
    contract.checks.iter().any(|check| {
        check.command.is_some()
            || matches!(check.builtin, Some(BuiltinCheck::RenderAssets { .. }))
    })
}

/// Only the chat associated with the active task can move a phase into a gate.
pub fn task_finished(
    store: &Store,
    env: &Env<'_>,
    run_id: &str,
    task_id: &TaskId,
    error: Option<String>,
) -> Result<Option<GateJob>, CommandError> {
    let mut run = load(store, run_id)?;
    if run.status != RunStatus::Running {
        return Ok(None);
    }
    let Some(index) = run.current_index() else {
        return Ok(None);
    };
    {
        let stage = &mut run.stages[index];
        if stage.status != StageStatus::Working || stage.task_id.as_ref() != Some(task_id) {
            return Ok(None);
        }
        reconcile_correction(store, stage)?;
    }
    if let Some(error) = error {
        let project = load_project(store, &run.project_id)?;
        let folder = PathBuf::from(&project.folder);
        let stage_id = run.stages[index].id.clone();
        let mut limits = load_limits(&folder, &run.id, &stage_id);
        let kind = runtime_limits::classify_failure(&error);
        let action = limits.on_failure(kind);
        save_limits(&folder, &run.id, &stage_id, &limits);
        match action {
            runtime_limits::FailureAction::Retry {
                kind, attempt, ..
            } => {
                let note = format!(
                    "{} failure; retrying (attempt {}): {error}",
                    kind.as_str(),
                    attempt
                );
                run.stages[index].error = Some(note);
                run.open_stage(store, env, &project, index, true, false)?;
                run.stages[index].correction_pending = false;
                run.save(store, false, None)?;
                return Ok(None);
            }
            runtime_limits::FailureAction::Fail {
                kind,
                refinable,
                reason,
            } => {
                let message = if matches!(
                    kind,
                    runtime_limits::FailureKind::Config | runtime_limits::FailureKind::Auth
                ) {
                    format!("{} failure: {error}", kind.as_str())
                } else if !refinable && !matches!(kind, runtime_limits::FailureKind::Other) {
                    format!("{} failure ({reason}): {error}", kind.as_str())
                } else {
                    error
                };
                settle(store, env, run, failed_gate(message), false)?;
                return Ok(None);
            }
        }
    }
    let project = load_project(store, &run.project_id)?;
    let folder = PathBuf::from(&project.folder);
    let phase = blueprint(run.kind)
        .and_then(|blueprint| blueprint.phases.get(index))
        .ok_or_else(|| rejected("The project has no blueprint for this phase."))?;
    if run.kind == ProjectKind::Web && phase.id == "assets" {
        if let Some(error) = missing_output(&folder, &[PIPELINE_SCENE.into()]) {
            settle(store, env, run, failed_gate(error), false)?;
            return Ok(None);
        }
    }
    let config = AcceptanceConfig::load(&folder);
    let produces = acceptance::localize_produces(
        &phase.produces.iter().map(|path| (*path).to_string()).collect::<Vec<_>>(),
        &crate::prompt_env::PromptEnvironment::from_current(&folder),
    );
    let contract = acceptance::build_contract(
        &project,
        phase.id,
        phase.title,
        phase.output,
        phase.gate,
        &produces,
        &folder,
        &config,
    );
    let round = run.stages[index].corrections;
    if contract_needs_job(&contract) {
        {
            let stage = &mut run.stages[index];
            stage.status = StageStatus::Checking;
            stage.acceptance = None;
        }
        run.save(store, false, None)?;
        return Ok(Some(GateJob {
            run_id: run.id,
            revision: run.revision,
            folder,
            contract,
            round,
            unknown_policy: config.unknown_policy(),
        }));
    }
    let checks: Vec<CheckResult> = contract
        .checks
        .iter()
        .map(|spec| execute_check(&folder, &contract, spec))
        .collect();
    let report = AcceptanceReport::assemble_with_policy(
        &run.id,
        &contract,
        round,
        checks,
        Vec::new(),
        config.unknown_policy(),
    );
    if let Err(error) = acceptance::write_artifact(&folder, &report) {
        eprintln!("ADA: could not write acceptance artifact for {}: {error}", run.id);
    }
    let metric_task = run.stages[index]
        .task_id
        .as_ref()
        .map(|id| id.as_str().to_owned());
    if let Err(error) = crate::quality::record_acceptance_report(
        store,
        crate::quality::QualitySource::Pipeline,
        Some(run.project_id.as_str()),
        metric_task.as_deref(),
        &report,
        env.now_ms,
    ) {
        eprintln!("ADA: could not record quality metric for {}: {error}", run.id);
    }
    let passed = report.passed;
    let summary = report.failure_summary();
    {
        let stage = &mut run.stages[index];
        stage.acceptance = Some(report);
        if passed {
            stage.status = StageStatus::Confirm;
        }
    }
    if passed {
        run.save(store, false, None)?;
        return Ok(None);
    }
    settle(store, env, run, failed_gate(summary), false)?;
    Ok(None)
}

pub fn finish_gate(
    store: &Store,
    env: &Env<'_>,
    finished: GateFinished,
) -> Result<Outcome, CommandError> {
    let mut run = load(store, &finished.run_id)?;
    if run.status != RunStatus::Running
        || run.revision != finished.revision
        || !run
            .current()
            .is_some_and(|stage| stage.status == StageStatus::Checking)
    {
        return Err(StoreError::Conflict { entity: "pipeline" }.into());
    }
    let index = run
        .current_index()
        .ok_or_else(|| rejected("The pipeline is complete."))?;
    if let Some(report) = &finished.report {
        let metric_task = run.stages[index]
            .task_id
            .as_ref()
            .map(|id| id.as_str().to_owned());
        if let Err(error) = crate::quality::record_acceptance_report(
            store,
            crate::quality::QualitySource::Pipeline,
            Some(run.project_id.as_str()),
            metric_task.as_deref(),
            report,
            env.now_ms,
        ) {
            eprintln!("ADA: could not record quality metric for {}: {error}", run.id);
        }
    }
    run.stages[index].acceptance = finished.report;
    settle(store, env, run, finished.result, true)
}

fn failed_gate(error: String) -> GateResult {
    GateResult {
        ok: false,
        exit_code: None,
        output: String::new(),
        error: Some(error),
    }
}

fn check_criterion(contract: &AcceptanceContract, spec: &CheckSpec) -> Option<String> {
    if spec.id.starts_with("gate-") {
        return Some(format!("gate:{}", contract.phase));
    }
    let candidate = format!("check:{}", spec.id);
    contract
        .criteria
        .iter()
        .any(|criterion| criterion.id == candidate)
        .then_some(candidate)
}

fn execute_check(folder: &Path, contract: &AcceptanceContract, spec: &CheckSpec) -> CheckResult {
    if let Some(builtin) = &spec.builtin {
        return execute_builtin_check(folder, spec, builtin);
    }
    let Some(command) = &spec.command else {
        let error = "No executable shell was detected in the runtime environment; this check could not run.".to_owned();
        return CheckResult {
            id: spec.id.clone(),
            kind: spec.kind,
            title: spec.title.clone(),
            required: spec.required,
            weight: spec.weight,
            passed: false,
            exit_code: None,
            output: String::new(),
            error: Some(error.clone()),
            claims: vec![Claim {
                id: format!("{}:not-run", spec.id),
                criterion: check_criterion(contract, spec),
                kind: spec.kind,
                text: format!("Check {} ran with a detected shell", spec.id),
                passed: false,
                expected: Some("executable shell detected".into()),
                actual: Some("no shell detected".into()),
                artifact: None,
            }],
            unknowns: vec![Unknown {
                id: spec.id.clone(),
                criterion: check_criterion(contract, spec),
                kind: Some(spec.kind),
                text: error,
                value: None,
            }],
        };
    };
    let (gate_result, raw) = match run_gate_raw(folder, command, Duration::from_secs(600)) {
        Ok(result) => result,
        Err(error) => {
            let message = error.to_string();
            let claim = Claim {
                id: format!("{}:exit", spec.id),
                criterion: check_criterion(contract, spec),
                kind: spec.kind,
                text: format!("Command succeeds: {command}"),
                passed: false,
                expected: Some("exit code 0".into()),
                actual: Some(message.clone()),
                artifact: None,
            };
            return CheckResult {
                id: spec.id.clone(),
                kind: spec.kind,
                title: spec.title.clone(),
                required: spec.required,
                weight: spec.weight,
                passed: false,
                exit_code: None,
                output: String::new(),
                error: Some(message),
                claims: vec![claim],
                unknowns: Vec::new(),
            };
        }
    };
    let (parsed_claims, unknowns) = acceptance::parse_structured_output(&raw, spec.kind);
    let mut claims = Vec::with_capacity(1 + parsed_claims.len());
    claims.push(Claim {
        id: format!("{}:exit", spec.id),
        criterion: check_criterion(contract, spec),
        kind: spec.kind,
        text: format!("Command exits 0: {command}"),
        passed: gate_result.ok,
        expected: Some("exit code 0".into()),
        actual: Some(match gate_result.exit_code {
            Some(code) => format!("exit code {code}"),
            None => gate_result
                .error
                .clone()
                .unwrap_or_else(|| "no exit code".into()),
        }),
        artifact: None,
    });
    claims.extend(parsed_claims);
    let claims_ok = claims.iter().all(|claim| claim.passed);
    let passed = gate_result.ok && claims_ok;
    let error = if gate_result.ok && !claims_ok {
        let failed = claims
            .iter()
            .filter(|claim| !claim.passed)
            .map(|claim| format!("[{}] {}", claim.id, claim.text))
            .collect::<Vec<_>>()
            .join("; ");
        Some(format!("Failed claims: {failed}"))
    } else {
        gate_result.error.clone()
    };
    CheckResult {
        id: spec.id.clone(),
        kind: spec.kind,
        title: spec.title.clone(),
        required: spec.required,
        weight: spec.weight,
        passed,
        exit_code: gate_result.exit_code,
        output: gate_result.output,
        error,
        claims,
        unknowns,
    }
}

fn execute_builtin_check(
    folder: &Path,
    spec: &CheckSpec,
    builtin: &BuiltinCheck,
) -> CheckResult {
    match builtin {
        BuiltinCheck::Outputs { outputs } => {
            let mut claims = Vec::new();
            let mut first_error = None;
            for output in outputs {
                let missing = missing_output(folder, std::slice::from_ref(output));
                if let Some(error) = &missing
                    && first_error.is_none()
                {
                    first_error = Some(error.clone());
                }
                let passed = missing.is_none();
                claims.push(Claim {
                    id: format!("output:{output}"),
                    criterion: Some(format!("output:{output}")),
                    kind: CheckKind::Outputs,
                    text: format!("Project output exists: {output}"),
                    passed,
                    expected: Some("file exists".into()),
                    actual: Some(
                        missing
                            .unwrap_or_else(|| "present".into()),
                    ),
                    artifact: None,
                });
            }
            let passed = claims.iter().all(|claim| claim.passed);
            CheckResult {
                id: spec.id.clone(),
                kind: spec.kind,
                title: spec.title.clone(),
                required: spec.required,
                weight: spec.weight,
                passed,
                exit_code: None,
                output: String::new(),
                error: first_error,
                claims,
                unknowns: Vec::new(),
            }
        }
        BuiltinCheck::ProjectFiles { extensions } => {
            let excluded = ["node_modules", "dist", "target", ".git", ".ada"];
            let mut found = None;
            for entry in walkdir::WalkDir::new(folder)
                .follow_root_links(false)
                .into_iter()
                .filter_map(Result::ok)
            {
                if !entry.file_type().is_file() {
                    continue;
                }
                let relative = entry.path().strip_prefix(folder).unwrap_or(entry.path());
                let skipped = relative.components().any(|component| match component {
                    std::path::Component::Normal(name) => {
                        let name = name.to_string_lossy();
                        name.starts_with('.') || excluded.contains(&name.as_ref())
                    }
                    _ => false,
                });
                if skipped {
                    continue;
                }
                let extension = entry
                    .path()
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if extensions
                    .iter()
                    .any(|wanted| wanted.eq_ignore_ascii_case(&extension))
                {
                    found = Some(relative.to_string_lossy().into_owned());
                    break;
                }
            }
            let passed = found.is_some();
            let claim = Claim {
                id: "project-files".into(),
                criterion: Some("check:project-files".into()),
                kind: CheckKind::Build,
                text: "Project contains at least one source file".into(),
                passed,
                expected: Some(format!(
                    "at least one file with extension: {}",
                    extensions.join(", ")
                )),
                actual: Some(found.unwrap_or_else(|| "none found".into())),
                artifact: None,
            };
            CheckResult {
                id: spec.id.clone(),
                kind: spec.kind,
                title: spec.title.clone(),
                required: spec.required,
                weight: spec.weight,
                passed,
                exit_code: None,
                output: String::new(),
                error: (!passed)
                    .then(|| "no project source files found".into()),
                claims: vec![claim],
                unknowns: Vec::new(),
            }
        }
        BuiltinCheck::RenderAssets { outputs } => match crate::render::pipeline_assets(folder) {
            Ok(()) => {
                let missing = missing_output(folder, outputs.as_slice());
                let passed = missing.is_none();
                let actual = missing
                    .clone()
                    .unwrap_or_else(|| format!("rendered {}", outputs.join(", ")));
                let claim = Claim {
                    id: "render-assets".into(),
                    criterion: Some("check:render-assets".into()),
                    kind: CheckKind::SelfTest,
                    text: spec.title.clone(),
                    passed,
                    expected: Some(format!("rendered files: {}", outputs.join(", "))),
                    actual: Some(actual),
                    artifact: None,
                };
                CheckResult {
                    id: spec.id.clone(),
                    kind: spec.kind,
                    title: spec.title.clone(),
                    required: spec.required,
                    weight: spec.weight,
                    passed,
                    exit_code: None,
                    output: String::new(),
                    error: missing,
                    claims: vec![claim],
                    unknowns: Vec::new(),
                }
            }
            Err(error) => {
                let claim = Claim {
                    id: "render-assets".into(),
                    criterion: Some("check:render-assets".into()),
                    kind: CheckKind::SelfTest,
                    text: spec.title.clone(),
                    passed: false,
                    expected: Some(format!("rendered files: {}", outputs.join(", "))),
                    actual: Some(error.clone()),
                    artifact: None,
                };
                CheckResult {
                    id: spec.id.clone(),
                    kind: spec.kind,
                    title: spec.title.clone(),
                    required: spec.required,
                    weight: spec.weight,
                    passed: false,
                    exit_code: None,
                    output: String::new(),
                    error: Some(error),
                    claims: vec![claim],
                    unknowns: Vec::new(),
                }
            }
        },
    }
}

fn gate_result_from_report(report: &AcceptanceReport) -> GateResult {
    let primary = report
        .checks
        .iter()
        .find(|check| check.id.starts_with("gate-"))
        .or_else(|| {
            report
                .checks
                .iter()
                .find(|check| check.id == "render-assets")
        })
        .or_else(|| {
            report
                .checks
                .iter()
                .find(|check| check.kind != CheckKind::Outputs)
        })
        .or_else(|| report.checks.first());
    let output = primary
        .map(|check| check.output.clone())
        .filter(|output| !output.is_empty())
        .or_else(|| {
            report
                .checks
                .iter()
                .find(|check| !check.passed && !check.output.is_empty())
                .map(|check| check.output.clone())
        })
        .unwrap_or_default();
    GateResult {
        ok: report.passed,
        exit_code: primary.and_then(|check| check.exit_code),
        output,
        error: (!report.passed).then(|| report.failure_summary()),
    }
}

impl GateJob {
    pub fn run(self) -> GateFinished {
        let mut limits = runtime_limits::RuntimeLimits::new();
        let checks: Vec<CheckResult> = self
            .contract
            .checks
            .iter()
            .map(|spec| {
                let mut result = execute_check(&self.folder, &self.contract, spec);
                if !result.passed
                    && result
                        .error
                        .as_deref()
                        .is_some_and(runtime_limits::is_check_operational)
                    && let runtime_limits::FailureAction::Retry { wait, .. } = limits
                        .on_failure(runtime_limits::FailureKind::CheckOperational)
                {
                    if !wait.is_zero() {
                        std::thread::sleep(wait);
                    }
                    result = execute_check(&self.folder, &self.contract, spec);
                }
                result
            })
            .collect();
        let report = AcceptanceReport::assemble_with_policy(
            &self.run_id,
            &self.contract,
            self.round,
            checks,
            Vec::new(),
            self.unknown_policy,
        );
        if let Err(error) = acceptance::write_artifact(&self.folder, &report) {
            eprintln!(
                "ADA: could not write acceptance artifact for {}: {error}",
                self.run_id
            );
        }
        let result = gate_result_from_report(&report);
        GateFinished {
            run_id: self.run_id,
            revision: self.revision,
            result,
            report: Some(report),
        }
    }
}

fn bundled(name: &str) -> PathBuf {
    std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name(name))
        .filter(|path| path.is_file())
        .unwrap_or_else(|| PathBuf::from(name))
}

/// Every pipeline gate runs inside the portable OS sandbox (Bubblewrap on Linux, `sandbox-exec`
/// on macOS, real Windows confinement on Windows): no host root, no host HOME, no network, a
/// minimal read-only runtime, and only the project folder writable. The bundled
/// `ada-game`/`ada-render` binaries are exposed read-only when a gate names them.
struct GateSandbox {
    backend: SandboxBackend,
    command: sandbox::SandboxCommand,
    _profile: Option<tempfile::NamedTempFile>,
    _home: Option<tempfile::TempDir>,
}

fn bundled_file(name: &str) -> io::Result<PathBuf> {
    let path = bundled(name);
    path.canonicalize()
        .ok()
        .filter(|path| path.is_file())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                format!("Pipeline gate requires the bundled {name} binary and it was not found"),
            )
        })
}

fn gate_pipeline_variables(
    script: &str,
    scratch: Option<&Path>,
    resolve_bundled: impl Fn(&str) -> io::Result<PathBuf>,
) -> io::Result<(Vec<(String, String)>, Vec<PathBuf>)> {
    let mut env = Vec::new();
    let mut binaries = Vec::new();
    for (variable, name) in [
        ("ADA_PIPELINE_GAME", "ada-game"),
        ("ADA_PIPELINE_RENDER", "ada-render"),
    ] {
        if script.contains(&format!("${variable}")) {
            let path = resolve_bundled(name)?;
            binaries.push(path.clone());
            env.push((variable.to_owned(), path.display().to_string()));
        }
    }
    if let Some(scratch) = scratch {
        env.push((
            "ADA_PIPELINE_SCRATCH".to_owned(),
            scratch.display().to_string(),
        ));
    }
    Ok((env, binaries))
}

fn gate_sandbox_spec(
    os: TargetOs,
    root: &Path,
    home: &Path,
    shell: &Path,
    script: &str,
    binaries: &[PathBuf],
) -> SandboxSpec {
    let args = if os == TargetOs::Windows {
        vec!["/C".into(), script.to_owned()]
    } else {
        vec!["-c".into(), script.to_owned()]
    };
    SandboxSpec {
        kind: ProfileKind::Pipeline,
        root: root.to_path_buf(),
        root_writable: true,
        run_home: home.to_path_buf(),
        readonly_source: None,
        network: false,
        extra_read_only: binaries.to_vec(),
        extra_write: Vec::new(),
        executable: shell.to_path_buf(),
        args,
        host_home: crate::platform::dirs::home_dir(),
    }
}

fn gate_command(
    folder: &Path,
    script: &str,
    scratch: Option<&Path>,
) -> io::Result<GateSandbox> {
    let root = folder.canonicalize()?;
    let os = TargetOs::current();
    let resolved = sandbox::resolve_backend().map_err(|message| {
        io::Error::new(io::ErrorKind::Unsupported, message)
    })?;
    match resolved.backend {
        SandboxBackend::Bwrap => {
            let mut command = sandbox::SandboxCommand::new(&resolved.program);
            command
                .env_clear()
                .env("PATH", "/usr/local/bin:/usr/bin:/bin")
                .env("HOME", "/tmp")
                .env("LC_ALL", "C.UTF-8")
                .args([
                    "--unshare-all",
                    "--die-with-parent",
                    "--new-session",
                    "--dev",
                    "/dev",
                    "--proc",
                    "/proc",
                    "--tmpfs",
                    "/tmp",
                    "--tmpfs",
                    "/home",
                ]);
            for path in [
                "/usr",
                "/bin",
                "/sbin",
                "/lib",
                "/lib64",
                "/etc/ld.so.cache",
            ] {
                if Path::new(path).exists() {
                    command.args(["--ro-bind", path, path]);
                }
            }
            command
                .arg("--bind")
                .arg(&root)
                .arg(&root)
                .arg("--chdir")
                .arg(&root);
            for (variable, name) in [
                ("ADA_PIPELINE_GAME", "ada-game"),
                ("ADA_PIPELINE_RENDER", "ada-render"),
            ] {
                if script.contains(&format!("${variable}")) {
                    let path = bundled(name);
                    let target = match path.canonicalize().ok().filter(|path| path.is_file()) {
                        Some(canonical) => {
                            let target = format!("/run/ada/{name}");
                            command.arg("--ro-bind").arg(&canonical).arg(&target);
                            target
                        }
                        None => path.display().to_string(),
                    };
                    command.env(variable, target);
                }
            }
            if let Some(scratch) = scratch {
                command.env("ADA_PIPELINE_SCRATCH", scratch);
            }
            let invocation = crate::runtime_env::current()
                .default_invocation()
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::Unsupported,
                        "no shell was detected in the runtime environment; pipeline gate refused",
                    )
                })?;
            command.arg("--").arg(&invocation.program);
            command.args(&invocation.args_prefix);
            command.arg(script);
            Ok(GateSandbox {
                backend: SandboxBackend::Bwrap,
                command,
                _profile: None,
                _home: None,
            })
        }
        SandboxBackend::SandboxExec => {
            let home = tempfile::Builder::new()
                .prefix("ada-gate-home-")
                .tempdir()?;
            let _ = crate::platform::fs::set_private_dir_mode(home.path());
            let shell = sandbox::resolve_shell_for(os).map_err(|_| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "the shell is unavailable on macOS; Pipeline gate refused",
                )
            })?;
            let (pipeline_env, binaries) =
                gate_pipeline_variables(script, scratch, bundled_file)?;
            let spec = gate_sandbox_spec(os, &root, home.path(), &shell, script, &binaries);
            let mut plan = sandbox::sandbox_exec_plan(&spec, &resolved.program)
                .map_err(|message| io::Error::new(io::ErrorKind::Unsupported, message))?;
            plan.command
                .current_dir(&root)
                .env_clear()
                .env("PATH", sandbox::default_path(os))
                .env("HOME", home.path())
                .env("TMPDIR", home.path())
                .env("LC_ALL", "C.UTF-8");
            for (key, value) in pipeline_env {
                plan.command.env(key, value);
            }
            Ok(GateSandbox {
                backend: SandboxBackend::SandboxExec,
                command: plan.command,
                _profile: plan.profile,
                _home: Some(home),
            })
        }
        SandboxBackend::Windows => {
            let home = tempfile::Builder::new()
                .prefix("ada-gate-home-")
                .tempdir()?;
            let _ = crate::platform::fs::set_private_dir_mode(home.path());
            let shell = sandbox::resolve_shell_for(os).map_err(|_| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "the shell is unavailable; Pipeline gate refused",
                )
            })?;
            let (pipeline_env, binaries) =
                gate_pipeline_variables(script, scratch, bundled_file)?;
            let spec = gate_sandbox_spec(os, &root, home.path(), &shell, script, &binaries);
            let mut command = sandbox::SandboxCommand::new(&shell);
            command
                .args(["/C", script])
                .current_dir(&root)
                .env_clear()
                .env("PATH", sandbox::default_path(os))
                .env("HOME", home.path())
                .env("LC_ALL", "C.UTF-8");
            for (key, value) in sandbox::windows_runtime_env(home.path(), home.path()) {
                command.env(key, value);
            }
            for (key, value) in pipeline_env {
                command.env(key, value);
            }
            command.confine_windows(&spec, &resolved).map_err(|message| {
                io::Error::new(io::ErrorKind::Unsupported, message)
            })?;
            Ok(GateSandbox {
                backend: SandboxBackend::Windows,
                command,
                _profile: None,
                _home: Some(home),
            })
        }
        SandboxBackend::Unsupported => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            sandbox::unavailable_message(os, "Pipeline gate"),
        )),
    }
}

fn run_gate_raw(folder: &Path, script: &str, timeout: Duration) -> io::Result<(GateResult, String)> {
    const CAP: usize = 8192;
    const RAW_CAP: usize = 65536;
    let folder = folder.canonicalize()?;
    if script.contains("$ADA_PIPELINE_GAME") {
        crate::game::level_in_project(&folder, Path::new("level.json"))
            .map_err(io::Error::other)?;
    }
    if script.contains("$ADA_PIPELINE_RENDER") {
        crate::render::html_in_project(&folder, Path::new("scene.html"))
            .map_err(io::Error::other)?;
    }
    if script.contains("dist/") {
        match std::fs::symlink_metadata(folder.join("dist")) {
            Ok(metadata) if !metadata.is_dir() => {
                return Err(io::Error::other("Choose a project directory for dist."));
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    let scratch = script
        .contains("$ADA_PIPELINE_SCRATCH")
        .then(|| {
            tempfile::Builder::new()
                .prefix(".ada-gate-")
                .tempdir_in(&folder)
        })
        .transpose()?;
    let GateSandbox {
        backend,
        mut command,
        _profile,
        _home,
    } = gate_command(
        &folder,
        script,
        scratch.as_ref().map(tempfile::TempDir::path),
    )?;
    command.new_process_group();
    let mut child = command
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .current_dir(&folder)
        .stdin(sandbox::SandboxStdio::Null)
        .stdout(sandbox::SandboxStdio::Piped)
        .stderr(sandbox::SandboxStdio::Piped)
        .spawn()
        .map_err(|error| {
            io::Error::new(
                error.kind(),
                format!(
                    "{}: {error}",
                    sandbox::spawn_failure_message(backend, "Pipeline gate")
                ),
            )
        })?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("cannot capture pipeline stdout"))?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("cannot capture pipeline stderr"))?;
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    let tx_out = tx.clone();
    let stdout_reader = std::thread::spawn(move || {
        let mut buffer = [0u8; 4096];
        loop {
            match stdout.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    if tx_out.send(buffer[..count].to_vec()).is_err() {
                        break;
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    });
    let stderr_reader = std::thread::spawn(move || {
        let mut buffer = [0u8; 4096];
        loop {
            match stderr.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    if tx.send(buffer[..count].to_vec()).is_err() {
                        break;
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    });

    let deadline = Instant::now() + timeout;
    let mut last = std::collections::VecDeque::with_capacity(CAP);
    let mut raw_buffer = std::collections::VecDeque::with_capacity(RAW_CAP);
    let outcome: io::Result<Option<sandbox::SandboxExitStatus>> = (|| {
        loop {
            // Bound each drain so even a child writing continuously is subject to the timeout.
            let status = child.try_wait()?;
            while let Ok(chunk) = rx.try_recv() {
                let excess = (last.len() + chunk.len()).saturating_sub(CAP);
                last.drain(..excess);
                last.extend(&chunk);
                let raw_excess = (raw_buffer.len() + chunk.len()).saturating_sub(RAW_CAP);
                raw_buffer.drain(..raw_excess);
                raw_buffer.extend(&chunk);
            }
            if status.is_some() || Instant::now() >= deadline {
                return Ok(status);
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    })();
    crate::platform::process::kill_process_group(child.id());
    let _ = child.wait();
    let _ = stdout_reader.join();
    let _ = stderr_reader.join();
    while let Ok(chunk) = rx.try_recv() {
        let excess = (last.len() + chunk.len()).saturating_sub(CAP);
        last.drain(..excess);
        last.extend(&chunk);
        let raw_excess = (raw_buffer.len() + chunk.len()).saturating_sub(RAW_CAP);
        raw_buffer.drain(..raw_excess);
        raw_buffer.extend(&chunk);
    }
    let status = outcome?;
    let raw = String::from_utf8_lossy(raw_buffer.make_contiguous()).into_owned();
    let output = String::from_utf8_lossy(last.make_contiguous());
    let lines = output.lines().rev().take(20).collect::<Vec<_>>();
    let output = redact_text(&lines.into_iter().rev().collect::<Vec<_>>().join("\n"));
    let ok = status.is_some_and(|status| status.success());
    let error = match status {
        None => Some("The check timed out after 10 minutes.".into()),
        Some(status) if !ok => Some(format!("Check failed ({status}).")),
        _ => None,
    };
    Ok((
        GateResult {
            ok,
            exit_code: status.and_then(|status| status.code()),
            output,
            error,
        },
        raw,
    ))
}

/// Runs the current phase's deterministic acceptance checks on demand (blocking; call it off the
/// UI thread). Writes the round artifact under `<project>/.ada/pipeline/...` and returns the
/// structured report with failed claims, exact values and unknown items.
pub fn self_check(store: &Store, run_id: &str) -> Result<AcceptanceReport, CommandError> {
    let mut run = load(store, run_id)?;
    let index = run
        .current_index()
        .ok_or_else(|| rejected("The pipeline is complete."))?;
    let project = load_project(store, &run.project_id)?;
    let folder = PathBuf::from(&project.folder);
    let phase = blueprint(run.kind)
        .and_then(|blueprint| blueprint.phases.get(index))
        .ok_or_else(|| rejected("The project has no blueprint for this phase."))?;
    let config = AcceptanceConfig::load(&folder);
    let produces = acceptance::localize_produces(
        &phase.produces.iter().map(|path| (*path).to_string()).collect::<Vec<_>>(),
        &crate::prompt_env::PromptEnvironment::from_current(&folder),
    );
    let contract = acceptance::build_contract(
        &project,
        phase.id,
        phase.title,
        phase.output,
        phase.gate,
        &produces,
        &folder,
        &config,
    );
    let round = run.stages[index].corrections;
    let checks: Vec<CheckResult> = contract
        .checks
        .iter()
        .map(|spec| execute_check(&folder, &contract, spec))
        .collect();
    let report = AcceptanceReport::assemble_with_policy(
        run_id,
        &contract,
        round,
        checks,
        Vec::new(),
        config.unknown_policy(),
    );
    if let Err(error) = acceptance::write_artifact(&folder, &report) {
        eprintln!(
            "ADA: could not write acceptance artifact for {run_id}: {error}"
        );
    }
    let metric_task = run.stages[index]
        .task_id
        .as_ref()
        .map(|id| id.as_str().to_owned());
    if let Err(error) = crate::quality::record_acceptance_report(
        store,
        crate::quality::QualitySource::Pipeline,
        Some(run.project_id.as_str()),
        metric_task.as_deref(),
        &report,
        crate::builder::runs::now_ms(),
    ) {
        eprintln!("ADA: could not record quality metric for {run_id}: {error}");
    }
    run.stages[index].acceptance = Some(report.clone());
    run.save(store, false, None)?;
    Ok(report)
}

/// Handles the `pipeline.selfcheck` post (`{ "runId": "…" }`) by running the real
/// [`self_check`] oracle (same sandbox/gate checks, artifact and quality record) and returning
/// the structured [`AcceptanceReport`] as JSON. Call it off the UI thread: gate commands block.
pub fn self_check_event(store: &Store, data: &Value) -> Result<Value, String> {
    let request: SelfCheckRequest = serde_json::from_value(data.clone())
        .map_err(|error| format!("invalid pipeline.selfcheck request: {error}"))?;
    let run_id = request.run_id.trim();
    if run_id.is_empty() {
        return Err("runId must be a non-empty string".into());
    }
    let report = self_check(store, run_id).map_err(|error| error.to_string())?;
    serde_json::to_value(&report)
        .map_err(|error| format!("cannot serialize the acceptance report: {error}"))
}

// Task-state verification also handles preflight errors (credentials, budget) before chat writes.
pub fn task_error(
    store: &Store,
    task_id: &TaskId,
    error: Option<&str>,
) -> Result<Option<Option<String>>, StoreError> {
    Ok(match (store.tasks().get(task_id)?, error) {
        (Some(task), None) if task.state == TaskState::Done => Some(None),
        (Some(task), Some(error))
            if matches!(
                task.state,
                TaskState::Pending | TaskState::Failed | TaskState::Cancelled
            ) =>
        {
            Some(Some(if task.error.is_empty() {
                error.to_owned()
            } else {
                task.error
            }))
        }
        (None, Some(error)) => Some(Some(error.to_owned())),
        _ => None,
    })
}

