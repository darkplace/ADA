//! The Generate panel's runtime: ComfyUI image generation behind the `generate.*` contract.
//!
//! Commands, view to app (a post: an action name and one camelCase JSON object):
//!
//! * `generate.request` `{ jobId, projectId, prompt, values?, name?, sourceAssetId?,
//!   presetId?, setId?, parentId? }`: starts one job. `jobId` is chosen by the view and tags
//!   every event of the job. `presetId`, `setId` and `parentId` are recorded in the recipe of the
//!   asset the job produces (see [`crate::recipe`]); they never reach ComfyUI.
//! * `generate.image` `{ jobId, projectId, values, name?, workflow?, sourceAssetId?, presetId?,
//!   setId?, parentId? }`: the same
//!   job through the legacy tray's shape. `values.prompt` is the prompt when `prompt` is absent,
//!   `values.seed` (decimal) pins the seed, `name` seeds the file name and `sourceAssetId` is an
//!   asset id from `media.url`/`assets.library` that fills the workflow's `LoadImage` node. A
//!   workflow that has one (`qwen-edit-2511`, the legacy edit graph) needs it: sending the graph
//!   with its placeholder name is refused, as the legacy refuses it (`core.ts:1128`).
//!   There is no separate reply: it ends in `generate.done` (or `generate.error`) like any job.
//! * `generate.cancel` `{ jobId }`.
//! * `generate.workflows` `{}`: discovery; answers with an event of the same name.
//! * `generate.status` `{}`: one entry per media engine; answers with an event of the same name.
//! * `generate.speech` `{ jobId, projectId, text, voice? }`: Piper synthesises `text` with `voice`
//!   (`settings.mediaEngines.piper.model` when absent) or the first voice the server publishes
//!   (`pickVoice`, `engines.ts:92-94`). The WAV lands in `<project>/media/generated/` and its
//!   sidecar records the voice; it answers, once, with an event of the same name:
//!   `{ jobId, path, bytes, asset }` or `{ jobId, code, message, url? }`.
//! * `generate.transcribe` `{ jobId, projectId, assetId }`: the project's Whisper server
//!   transcribes one audio asset and answers with `{ jobId, assetId, text }` or
//!   `{ jobId, assetId, code, message, url? }`, under the command's own name.
//!
//! The two audio commands are one request and one answer, not queued jobs: the legacy has no
//! progress for them (`piperSpeech` and `whisperTranscribe` are one call each), so neither a
//! `queued` nor a `cancelled` is ever sent.
//!
//! The paid providers live in [`providers`] and answer their own events: `media.providers` lists
//! ElevenLabs and Higgsfield with their prices and key state, `media.speech`, `media.sfx` and
//! `media.higgsfield` call one and keep the result in the project's library.
//!
//! Events, app to view (a host event, the same object shape):
//!
//! * `generate.queued` `{ jobId, promptId }`: ComfyUI accepted the job.
//! * `generate.progress` `{ jobId, promptId, elapsedMs, state?, queuePosition? }`: sent on each
//!   poll. `state` is `"queued"` or `"running"` and only present when ComfyUI's `/queue` says so;
//!   `queuePosition` (1 is next) only while queued. There is never a percentage.
//! * `generate.done` `{ jobId, promptId, path, bytes, width, height, asset }`, where `asset` is
//!   `{ id, name, kind, mime, bytes }` and names the entry `assets.library` and `media.url` see.
//! * `generate.error` `{ jobId, code, message, terminal, url?, node? }`. `terminal: false` is
//!   only `cancel-failed`: the job keeps running and a `done`, `error` or `cancelled` follows.
//! * `generate.cancelled` `{ jobId }`.
//! * `generate.workflows` `{ engine, workflows, declared, mediaWorkflows }`: `mediaWorkflows` is
//!   `{ id, name, kind, needsImage }` per embedded workflow, the shape the legacy tray reads.
//! * `generate.status` `{ comfyui, piper }`: see [`status`].
//!
//! Exactly one of `done`, a terminal `error` or `cancelled` ends each job; whichever is reached
//! first wins and the other is discarded. Every job runs on its own thread; the UI thread only
//! parses the command and spawns, and never touches the network or waits for it.
mod comfy;
pub mod kit;
mod providers;
mod save;
mod workflow;

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use ada_domain::Project;
use serde::Deserialize;
use serde_json::{Value, json};

pub const REQUEST: &str = "generate.request";
pub const CANCEL: &str = "generate.cancel";
pub const START: &str = "generate.start";
pub const WORKFLOWS: &str = "generate.workflows";
pub const IMAGE: &str = "generate.image";
pub const STATUS: &str = "generate.status";
pub const SPEECH: &str = "generate.speech";
pub const TRANSCRIBE: &str = "generate.transcribe";
pub const COMMANDS: &[&str] = &[
    REQUEST,
    START,
    CANCEL,
    WORKFLOWS,
    IMAGE,
    STATUS,
    crate::engine_lifecycle::STOP,
    SPEECH,
    TRANSCRIBE,
    providers::LIST,
    providers::SPEECH,
    providers::SFX,
    providers::HIGGSFIELD,
];


fn workflows_for(engine: &Engine, saved: &[workflow::SavedWorkflow]) -> Value {
    let info = if engine.enabled {
        comfy::Client::new(&engine.url)
            .and_then(|client| client.object_info())
            .ok()
    } else {
        None
    };
    let state = if info.is_some() {
        "ok"
    } else if !engine.enabled && !engine.url.trim().is_empty() {
        "disabled"
    } else {
        "offline"
    };
    let mut entries: Vec<Value> = workflow::CATALOG.iter().map(|entry| {
        let missing = match &info {
            Some(info) => match workflow::render(entry.template, "", 0) {
                Ok(graph) => comfy::validate(&graph, info),
                Err(error) => vec![error.message],
            },
            None => vec![format!("engine {state}")],
        };
        json!({"id": entry.id, "label": entry.label, "category": entry.category, "available": missing.is_empty(), "missing": missing})
    }).collect();
    let empty_values = std::collections::BTreeMap::new();
    for entry in saved {
        let missing = match &info {
            Some(info) => match workflow::render_saved(&entry.graph, "", 0, &empty_values) {
                Ok(graph) => comfy::validate(&graph, info),
                Err(error) => vec![error.message],
            },
            None => vec![format!("engine {state}")],
        };
        entries.push(json!({
            "id": entry.id,
            "label": entry.name,
            "category": entry.category,
            "available": missing.is_empty(),
            "missing": missing,
        }));
    }
    let declared: Vec<Value> = workflow::DECLARED.iter().map(|(category, reason)| {
        json!({"category": category, "available": false, "reason": reason})
    }).collect();
    // The tray's own shape, from the same catalogue + saved settings workflows: `needsImage` is
    // derived from `LoadImage` nodes in the graph.
    let mut media: Vec<Value> = workflow::CATALOG.iter().map(|entry| {
        json!({
            "id": entry.id,
            "name": entry.label,
            "kind": entry.category.kind(),
            "needsImage": workflow::needs_image(entry.template),
        })
    }).collect();
    for entry in saved {
        media.push(json!({
            "id": entry.id,
            "name": entry.name,
            "kind": entry.kind,
            "needsImage": entry.needs_image,
        }));
    }
    json!({"engine": state, "workflows": entries, "declared": declared, "mediaWorkflows": media})
}

/// What each media engine can do right now, and why not when it cannot.
///
/// ComfyUI is probed with the same `/object_info` request generation uses, and Piper with its
/// `/voices` (`probePiper`, `engines.ts:56-69`): the list is what a speech request may name.
pub fn status(settings: &Value) -> Value {
    let engine = Engine::from_settings(settings);
    let comfyui = if !engine.enabled {
        json!({
            "ok": false,
            "url": engine.url,
            "error": "the ComfyUI engine is disabled in Settings",
        })
    } else if engine.url.is_empty() {
        json!({
            "ok": false,
            "url": "",
            "error": "the ComfyUI engine has no URL configured in Settings",
        })
    } else {
        match comfy::Client::new(&engine.url).and_then(|client| client.object_info()) {
            Ok(info) => json!({
                "ok": true,
                "url": engine.url,
                "nodes": info.as_object().map_or(0, serde_json::Map::len),
            }),
            Err(failure) => json!({
                "ok": false,
                "url": engine.url,
                "error": failure.message,
            }),
        }
    };
    let piper = &settings["mediaEngines"]["piper"];
    let (piper_url, piper_model) =
        crate::assets::engine_settings(settings, crate::assets::Engine::Piper);
    let piper_json = if !piper["enabled"].as_bool().unwrap_or(false) {
        json!({
            "ok": false,
            "enabled": false,
            "url": piper_url,
            "error": "the Piper engine is disabled in Settings",
        })
    } else if piper_url.is_empty() {
        json!({
            "ok": false,
            "enabled": true,
            "url": "",
            "error": "the Piper engine has no URL configured in Settings",
        })
    } else {
        let tested = crate::assets::engine_test_json(
            crate::assets::Engine::Piper,
            &piper_url,
            &piper_model,
        );
        json!({
            "ok": tested["ok"],
            "enabled": true,
            "url": piper_url,
            "choices": tested["choices"],
            "error": tested["error"],
        })
    };
    json!({
        "comfyui": comfyui,
        "piper": piper_json,
    })
}

pub const QUEUED: &str = "generate.queued";
pub const PROGRESS: &str = "generate.progress";
pub const DONE: &str = "generate.done";
pub const ERROR: &str = "generate.error";
pub const CANCELLED: &str = "generate.cancelled";
pub const EVENTS: [&str; 5] = [QUEUED, PROGRESS, DONE, ERROR, CANCELLED];

/// How often `/history` (and `/queue`) is polled.
pub const POLL: Duration = Duration::from_millis(500);
/// How long a job may wait for its image before `timeout`.
pub const TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// The longest prompt accepted, in characters.
pub const MAX_PROMPT_CHARS: usize = 4_000;
/// The longest speech text accepted, in characters (`api.ts:845`: `text` is 1–4000).
pub const MAX_SPEECH_CHARS: usize = 4_000;
/// How much of the spoken text the sidecar keeps, as `addGenerated` gets `slice(0, 2000)`.
pub const SPEECH_PROMPT_CHARS: usize = 2_000;
/// Free VRAM an image job asks for before it starts (`core.ts:1131`), in MiB.
pub const IMAGE_VRAM_MIB: f64 = 10_240.0;
const MAX_JOB_ID_CHARS: usize = 100;
/// The legacy's own caps for the recipe fields (`api.ts:846-862`): `presetId` and `setId` up to
/// 80 characters, `parentId` up to 64.
pub const MAX_PRESET_ID_CHARS: usize = 80;
pub const MAX_SET_ID_CHARS: usize = 80;
pub const MAX_PARENT_ID_CHARS: usize = 64;

/// The error codes of the contract. `InvalidRequest` is the one addition: a malformed command
/// (empty prompt, missing `jobId`, a job already running) has no other honest code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code {
    EngineDisabled,
    NoProjectFolder,
    Unreachable,
    BadResponse,
    WorkflowInvalid,
    Timeout,
    Cancelled,
    CancelFailed,
    SaveRejected,
    SaveFailed,
    InvalidRequest,
}

impl Code {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::EngineDisabled => "engine-disabled",
            Self::NoProjectFolder => "no-project-folder",
            Self::Unreachable => "unreachable",
            Self::BadResponse => "bad-response",
            Self::WorkflowInvalid => "workflow-invalid",
            Self::Timeout => "timeout",
            Self::Cancelled => "cancelled",
            Self::CancelFailed => "cancel-failed",
            Self::SaveRejected => "save-rejected",
            Self::SaveFailed => "save-failed",
            Self::InvalidRequest => "invalid-request",
        }
    }
}

/// Why a job did not produce an image: a code, a readable cause, the URL involved when there is
/// one and the ComfyUI node that failed when ComfyUI named it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub code: Code,
    pub message: String,
    pub url: Option<String>,
    pub node: Option<String>,
}

impl Failure {
    pub fn new(code: Code, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            url: None,
            node: None,
        }
    }

    pub fn with_url(mut self, url: &str) -> Self {
        self.url = Some(url.to_owned());
        self
    }
}

/// One event of the contract.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Queued {
        job_id: String,
        prompt_id: String,
    },
    Progress {
        job_id: String,
        prompt_id: String,
        elapsed_ms: u64,
        state: Option<&'static str>,
        queue_position: Option<usize>,
    },
    Done {
        job_id: String,
        prompt_id: String,
        path: String,
        bytes: u64,
        width: u32,
        height: u32,
        /// The library entry the saved file is, so the view can attach it by id.
        asset: crate::library::Asset,
    },
    Error {
        job_id: String,
        failure: Failure,
        terminal: bool,
    },
    Cancelled {
        job_id: String,
    },
}

impl Event {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Queued { .. } => QUEUED,
            Self::Progress { .. } => PROGRESS,
            Self::Done { .. } => DONE,
            Self::Error { .. } => ERROR,
            Self::Cancelled { .. } => CANCELLED,
        }
    }

    pub fn job_id(&self) -> &str {
        match self {
            Self::Queued { job_id, .. }
            | Self::Progress { job_id, .. }
            | Self::Done { job_id, .. }
            | Self::Error { job_id, .. }
            | Self::Cancelled { job_id } => job_id,
        }
    }

    pub fn data(&self) -> Value {
        match self {
            Self::Queued { job_id, prompt_id } => json!({ "jobId": job_id, "promptId": prompt_id }),
            Self::Progress {
                job_id,
                prompt_id,
                elapsed_ms,
                state,
                queue_position,
            } => {
                let mut data = json!({
                    "jobId": job_id, "promptId": prompt_id, "elapsedMs": elapsed_ms,
                });
                if let Some(state) = state {
                    data["state"] = json!(state);
                }
                if let Some(position) = queue_position {
                    data["queuePosition"] = json!(position);
                }
                data
            }
            Self::Done {
                job_id,
                prompt_id,
                path,
                bytes,
                width,
                height,
                asset,
            } => json!({
                "jobId": job_id, "promptId": prompt_id, "path": path,
                "bytes": bytes, "width": width, "height": height,
                "asset": {
                    "id": asset.id, "name": asset.name, "kind": asset.kind,
                    "mime": asset.mime, "bytes": asset.bytes,
                },
            }),
            Self::Error {
                job_id,
                failure,
                terminal,
            } => {
                let mut data = json!({
                    "jobId": job_id,
                    "code": failure.code.as_str(),
                    "message": failure.message,
                    "terminal": terminal,
                });
                if let Some(url) = &failure.url {
                    data["url"] = json!(url);
                }
                if let Some(node) = &failure.node {
                    data["node"] = json!(node);
                }
                data
            }
            Self::Cancelled { job_id } => json!({ "jobId": job_id }),
        }
    }
}

/// Delivers an event to the view. Called from job threads and, for a command that is refused
/// at once, from the caller's thread, so it must not block.
pub type Emit = Arc<dyn Fn(&'static str, Value) + Send + Sync>;

/// `generate.request` / `generate.image` data. `prompt` is optional here because the tray sends
/// it as `values.prompt`; [`Generator::start`] takes whichever is present.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestData {
    pub job_id: String,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub prompt: String,
    #[serde(default, alias = "workflowId")]
    pub workflow: Option<String>,
    /// The legacy form's values: `prompt`, `seed` and any other `{{key}}` the graph carries.
    #[serde(default)]
    pub values: std::collections::BTreeMap<String, String>,
    /// The display name the tray asked for; it seeds the file name, never escapes the folder.
    #[serde(default)]
    pub name: Option<String>,
    /// An asset id from `assets.library` whose picture fills the workflow's `LoadImage` node.
    #[serde(default)]
    pub source_asset_id: Option<String>,
    /// The asset-type preset the person used; recorded in the recipe, never sent to ComfyUI.
    #[serde(default)]
    pub preset_id: Option<String>,
    /// The set whose style contract this asset joins.
    #[serde(default)]
    pub set_id: Option<String>,
    /// The asset this one derives from, for a variation or a similar.
    #[serde(default)]
    pub parent_id: Option<String>,
}

/// `generate.cancel` data.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CancelData {
    pub job_id: String,
}

/// `generate.speech` data. `voice` is the one the person typed in the tray; without it the saved
/// `mediaEngines.piper.model` is used, as `generateSpeech` does (`core.ts:1107-1119`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpeechData {
    pub job_id: String,
    #[serde(default)]
    pub project_id: Option<String>,
    pub text: String,
    #[serde(default)]
    pub voice: Option<String>,
}

/// `generate.transcribe` data.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TranscribeData {
    pub job_id: String,
    #[serde(default)]
    pub project_id: Option<String>,
    pub asset_id: String,
}

/// `settings.mediaEngines.comfyui`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Engine {
    pub enabled: bool,
    pub url: String,
}

impl Engine {
    pub fn from_settings(settings: &Value) -> Self {
        let comfyui = &settings["mediaEngines"]["comfyui"];
        Self {
            enabled: comfyui["enabled"].as_bool().unwrap_or(false),
            url: comfyui["url"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .to_owned(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Timing {
    pub poll: Duration,
    pub timeout: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            poll: POLL,
            timeout: TIMEOUT,
        }
    }
}

/// Either an embedded catalogue workflow or a user-saved entry from `settings.mediaWorkflows`.
enum SelectedWorkflow {
    Catalog(&'static workflow::Workflow),
    Saved(workflow::SavedWorkflow),
}

impl SelectedWorkflow {
    fn id(&self) -> &str {
        match self {
            Self::Catalog(entry) => entry.id,
            Self::Saved(saved) => &saved.id,
        }
    }

    fn label(&self) -> &str {
        match self {
            Self::Catalog(entry) => entry.label,
            Self::Saved(saved) => &saved.name,
        }
    }

    fn requires_prompt(&self) -> bool {
        match self {
            Self::Catalog(_) => true,
            Self::Saved(saved) => workflow::has_prompt_marker(&saved.graph),
        }
    }
}

/// Everything one job needs, resolved before its thread starts.
struct Job {
    id: String,
    prompt: String,
    /// The name the tray asked for; it seeds the file name when present.
    name: Option<String>,
    /// Placeholders left for `workflow::fill_values` (`prompt` and `seed` are already applied).
    values: std::collections::BTreeMap<String, String>,
    seed: u64,
    /// Resolved inside the job thread: the id only, never a path from the view.
    source_asset_id: Option<String>,
    engine: Engine,
    lifecycle: Option<crate::engine_lifecycle::Config>,
    folder: Option<String>,
    timing: Timing,
    workflow: SelectedWorkflow,
    /// `settings.localEndpoint`, where the local model endpoint answers: the card is shared with
    /// it, so it is asked to unload before an image job (`core.ts:1131`).
    local_endpoint: String,
    /// Recipe-only metadata: recorded beside the asset, never sent to ComfyUI.
    preset_id: Option<String>,
    set_id: Option<String>,
    parent_id: Option<String>,
}

/// The jobs in flight (at most one: a second request while one runs is refused).
#[derive(Clone, Default)]
pub struct Generator {
    active: Arc<Mutex<HashMap<String, Sender<()>>>>,
    lifecycle: Option<&'static crate::engine_lifecycle::Lifecycle>,
}

impl Generator {
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn with_lifecycle() -> Self {
        Self { lifecycle: Some(crate::engine_lifecycle::shared()), ..Self::new() }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Sender<()>>> {
        self.active.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn is_active(&self) -> bool {
        !self.lock().is_empty()
    }

    /// Runs one post. Answers, through `emit`, without waiting for the network.
    pub fn handle(
        &self,
        projects: &[Project],
        settings: &Value,
        action: &str,
        data: Value,
        emit: &Emit,
    ) {
        match action {
            crate::engine_lifecycle::STOP => {
                if let (Some(lifecycle), Some(id)) = (self.lifecycle, data["id"].as_str()) {
                    lifecycle.stop(id);
                }
            }
            WORKFLOWS => {
                let engine = Engine::from_settings(settings);
                let saved = workflow::saved_from_settings(settings);
                let emit = emit.clone();
                let failure_emit = emit.clone();
                if let Err(error) = std::thread::Builder::new()
                    .name("ada-generate-workflows".into())
                    .spawn(move || {
                        emit(WORKFLOWS, workflows_for(&engine, &saved));
                    })
                {
                    refuse(
                        &failure_emit,
                        "",
                        format!("cannot query workflows: {error}"),
                    );
                }
            }
            STATUS => {
                let settings = settings.clone();
                let emit = emit.clone();
                let failure_emit = emit.clone();
                if let Err(error) = std::thread::Builder::new()
                    .name("ada-generate-status".into())
                    .spawn(move || {
                        emit(STATUS, status(&settings));
                    })
                {
                    refuse(
                        &failure_emit,
                        "",
                        format!("cannot query the engines: {error}"),
                    );
                }
            }
            REQUEST | START | IMAGE => match serde_json::from_value::<RequestData>(data) {
                Ok(request) => {
                    let id = request.workflow.as_deref().unwrap_or("raw-1024");
                    let selected = if let Some(entry) =
                        workflow::CATALOG.iter().find(|entry| entry.id == id)
                    {
                        SelectedWorkflow::Catalog(entry)
                    } else if let Some(saved) = workflow::saved_from_settings(settings)
                        .into_iter()
                        .find(|entry| entry.id == id)
                    {
                        SelectedWorkflow::Saved(saved)
                    } else {
                        return refuse(emit, &request.job_id, format!("unknown workflow {id}"));
                    };
                    let folder = request
                        .project_id
                        .as_deref()
                        .and_then(|id| projects.iter().find(|p| p.id.as_str() == id))
                        .map(|project| project.folder.clone());
                    let engine = Engine::from_settings(settings);
                    let local_endpoint = settings["localEndpoint"]
                        .as_str()
                        .unwrap_or_default()
                        .trim()
                        .to_owned();
                    self.start_selected(
                        request,
                        folder,
                        engine,
                        self.lifecycle.map(|_| crate::engine_lifecycle::Config::media(
                            settings, crate::assets::Engine::Comfyui,
                        )),
                        local_endpoint,
                        Timing::default(),
                        selected,
                        emit,
                    );
                }
                Err(error) => refuse(emit, "", format!("malformed {action}: {error}")),
            },
            CANCEL => match serde_json::from_value::<CancelData>(data) {
                Ok(cancel) => self.cancel(&cancel.job_id, emit),
                Err(error) => refuse(emit, "", format!("malformed {CANCEL}: {error}")),
            },
            // The paid providers keep their own threads, registry and events (see `providers`).
            providers::LIST | providers::SPEECH | providers::SFX | providers::HIGGSFIELD => {
                providers::handle(projects, action, data, emit);
            }
            SPEECH => match serde_json::from_value::<SpeechData>(data) {
                Ok(speech) => self.speech(projects, settings, speech, emit),
                Err(error) => refuse_named(
                    emit,
                    SPEECH,
                    "",
                    Failure::new(Code::InvalidRequest, format!("malformed {SPEECH}: {error}")),
                ),
            },
            TRANSCRIBE => match serde_json::from_value::<TranscribeData>(data) {
                Ok(transcribe) => self.transcribe(projects, settings, transcribe, emit),
                Err(error) => refuse_named(
                    emit,
                    TRANSCRIBE,
                    "",
                    Failure::new(
                        Code::InvalidRequest,
                        format!("malformed {TRANSCRIBE}: {error}"),
                    ),
                ),
            },
            other => refuse(emit, "", format!("unknown generate command {other}")),
        }
    }


    #[allow(clippy::too_many_arguments)]
    fn start_selected(
        &self,
        request: RequestData,
        folder: Option<String>,
        engine: Engine,
        lifecycle: Option<crate::engine_lifecycle::Config>,
        local_endpoint: String,
        timing: Timing,
        workflow: SelectedWorkflow,
        emit: &Emit,
    ) {
        let id = request.job_id.trim().to_owned();
        let prompt = match request.prompt.trim() {
            "" => request
                .values
                .get("prompt")
                .map(|prompt| prompt.trim())
                .unwrap_or_default(),
            prompt => prompt,
        }
        .to_owned();
        if id.is_empty() || id.chars().count() > MAX_JOB_ID_CHARS {
            return refuse(
                emit,
                &id,
                format!("jobId must be 1 to {MAX_JOB_ID_CHARS} characters"),
            );
        }
        if (workflow.requires_prompt() && prompt.is_empty())
            || prompt.chars().count() > MAX_PROMPT_CHARS
        {
            return refuse(
                emit,
                &id,
                format!("the prompt must be 1 to {MAX_PROMPT_CHARS} characters"),
            );
        }
        let seed = match request.values.get("seed").map(|seed| seed.trim()) {
            None | Some("") => workflow::random_seed(),
            Some(text) => match text.parse::<u64>() {
                Ok(seed) if seed <= workflow::MAX_SEED => seed,
                _ => {
                    return refuse(
                        emit,
                        &id,
                        format!(
                            "the seed must be a whole number from 0 to {}",
                            workflow::MAX_SEED
                        ),
                    );
                }
            },
        };
        let name = request
            .name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned);
        let source_asset_id = request
            .source_asset_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned);
        let preset_id =
            match bounded_id("presetId", request.preset_id.as_deref(), MAX_PRESET_ID_CHARS) {
                Ok(id) => id,
                Err(reason) => return refuse(emit, &id, reason),
            };
        let set_id = match bounded_id("setId", request.set_id.as_deref(), MAX_SET_ID_CHARS) {
            Ok(id) => id,
            Err(reason) => return refuse(emit, &id, reason),
        };
        let parent_id =
            match bounded_id("parentId", request.parent_id.as_deref(), MAX_PARENT_ID_CHARS) {
                Ok(id) => id,
                Err(reason) => return refuse(emit, &id, reason),
            };
        let (cancel_tx, cancel_rx) = mpsc::channel();
        {
            let mut active = self.lock();
            if !active.is_empty() {
                return refuse(emit, &id, "a generation is already running".to_owned());
            }
            active.insert(id.clone(), cancel_tx);
        }
        let job = Job {
            id: id.clone(),
            prompt,
            name,
            values: request.values,
            seed,
            source_asset_id,
            engine,
            lifecycle,
            folder,
            timing,
            workflow,
            local_endpoint,
            preset_id,
            set_id,
            parent_id,
        };
        let thread_emit = emit.clone();
        let registry = self.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("ada-generate-{id}"))
            .spawn(move || {
                let guard = Registered {
                    registry,
                    id: job.id.clone(),
                };
                run(&job, &cancel_rx, &|event: Event| {
                    thread_emit(event.name(), event.data());
                });
                drop(guard);
            });
        if let Err(error) = spawned {
            self.lock().remove(&id);
            refuse(
                emit,
                &id,
                format!("cannot start the generation thread: {error}"),
            );
        }
    }

    fn cancel(&self, job_id: &str, emit: &Emit) {
        let sent = self
            .lock()
            .get(job_id.trim())
            .map(|sender| sender.send(()).is_ok());
        if sent != Some(true) {
            refuse(
                emit,
                job_id,
                format!("there is no running job {job_id:?} to cancel"),
            );
        }
    }

    /// `generate.speech` (`generateSpeech`, `core.ts:1107-1119`, and `piperSpeech`,
    /// `engines.ts:100-128`): the engine must be on, answer its probe and publish a voice.
    fn speech(&self, projects: &[Project], settings: &Value, request: SpeechData, emit: &Emit) {
        let id = match job_id(&request.job_id) {
            Ok(id) => id,
            Err(reason) => {
                return refuse_named(
                    emit,
                    SPEECH,
                    request.job_id.trim(),
                    Failure::new(Code::InvalidRequest, reason),
                );
            }
        };
        let text = request.text.trim();
        if text.is_empty() || text.chars().count() > MAX_SPEECH_CHARS {
            return refuse_named(
                emit,
                SPEECH,
                &id,
                Failure::new(
                    Code::InvalidRequest,
                    format!("the text must be 1 to {MAX_SPEECH_CHARS} characters"),
                ),
            );
        }
        // The legacy checks the engine before it touches the project (`core.ts:1107-1112`): an
        // engine that is off is named as such even when no folder would be usable.
        let (url, model) = crate::assets::engine_settings(settings, crate::assets::Engine::Piper);
        if !settings["mediaEngines"]["piper"]["enabled"]
            .as_bool()
            .unwrap_or(false)
        {
            return refuse_named(
                emit,
                SPEECH,
                &id,
                Failure::new(Code::EngineDisabled, engine_off("Piper")).with_url(&url),
            );
        }
        // The tray's Voice field wins when it has one; otherwise the saved setting is the voice
        // `pickVoice` falls back from, exactly as `generateSpeech` passes `engine.model`.
        let voice = request
            .voice
            .as_deref()
            .map(str::trim)
            .filter(|voice| !voice.is_empty())
            .unwrap_or(&model)
            .to_owned();
        let destination = match save::Destination::preflight(folder_of(projects, request.project_id.as_deref()).as_deref()) {
            Ok(destination) => destination,
            Err(failure) => return refuse_named(emit, SPEECH, &id, failure),
        };
        let text = text.to_owned();
        let root = destination.root().to_path_buf();
        let thread_emit = emit.clone();
        let job = id.clone();
        let engine = crate::assets::Engine::Piper;
        let lifecycle = self.lifecycle.map(|manager| (manager, crate::engine_lifecycle::Config::media(settings, engine)));
        let spawned = std::thread::Builder::new()
            .name(format!("ada-generate-{id}"))
            .spawn(move || {
                let (_lease, choices) = match audio_ready(lifecycle, engine, &url, &model) {
                    Ok(ready) => ready,
                    Err(failure) => return refuse_named(&thread_emit, SPEECH, &job, failure),
                };
                let result = crate::assets::piper_speech(
                    &root,
                    crate::assets::PiperInput {
                        url: &url,
                        text: &text,
                        voice: &voice,
                        choices: &choices,
                    },
                );
                match result {
                    Ok(speech) => match crate::library::asset_at(&root, &speech.path) {
                        Some(asset) => {
                            let prompt: String =
                                text.chars().take(SPEECH_PROMPT_CHARS).collect();
                            if let Err(reason) = crate::recipe::write_speech(
                                &root,
                                &asset.id,
                                &speech.voice,
                                &prompt,
                            ) {
                                eprintln!(
                                    "ADA: the recipe of asset {} was not written: {reason}",
                                    asset.id
                                );
                            }
                            thread_emit(
                                SPEECH,
                                json!({
                                    "jobId": job,
                                    "path": speech.path.to_string_lossy(),
                                    "bytes": speech.bytes,
                                    "asset": {
                                        "id": asset.id,
                                        "name": asset.name,
                                        "kind": asset.kind,
                                        "mime": asset.mime,
                                        "bytes": asset.bytes,
                                    },
                                }),
                            );
                        }
                        None => refuse_named(
                            &thread_emit,
                            SPEECH,
                            &job,
                            Failure::new(
                                Code::SaveFailed,
                                format!(
                                    "the saved file {} is not inside the project's media folders",
                                    speech.path.display()
                                ),
                            ),
                        ),
                    },
                    Err(failure) => {
                        let failure = call_failure(failure).with_url(&url);
                        refuse_named(&thread_emit, SPEECH, &job, failure);
                    }
                }
            });
        if let Err(error) = spawned {
            refuse_named(
                emit,
                SPEECH,
                &id,
                Failure::new(
                    Code::InvalidRequest,
                    format!("cannot start the speech thread: {error}"),
                ),
            );
        }
    }

    /// `generate.transcribe` (`whisperTranscribe`, `engines.ts:131-139`) on one audio asset of the
    /// project's library.
    fn transcribe(
        &self,
        projects: &[Project],
        settings: &Value,
        request: TranscribeData,
        emit: &Emit,
    ) {
        let id = match job_id(&request.job_id) {
            Ok(id) => id,
            Err(reason) => {
                return refuse_named(
                    emit,
                    TRANSCRIBE,
                    request.job_id.trim(),
                    Failure::new(Code::InvalidRequest, reason),
                );
            }
        };
        let asset_id = request.asset_id.trim().to_owned();
        if asset_id.is_empty() {
            return refuse_named(
                emit,
                TRANSCRIBE,
                &id,
                Failure::new(Code::InvalidRequest, "an asset id is required"),
            );
        }
        let (url, model) =
            crate::assets::engine_settings(settings, crate::assets::Engine::Whisper);
        if !settings["mediaEngines"]["whisper"]["enabled"]
            .as_bool()
            .unwrap_or(false)
        {
            return refuse_named(
                emit,
                TRANSCRIBE,
                &id,
                Failure::new(Code::EngineDisabled, engine_off("Whisper")).with_url(&url),
            );
        }
        let destination = match save::Destination::preflight(folder_of(projects, request.project_id.as_deref()).as_deref()) {
            Ok(destination) => destination,
            Err(failure) => return refuse_named(emit, TRANSCRIBE, &id, failure),
        };
        let root = destination.root().to_path_buf();
        let Some(asset) = crate::library::find(&root, &asset_id) else {
            return refuse_named(
                emit,
                TRANSCRIBE,
                &id,
                Failure::new(
                    Code::InvalidRequest,
                    format!("no asset {asset_id} in the project's media library"),
                ),
            );
        };
        if asset.kind != "audio" {
            return refuse_named(
                emit,
                TRANSCRIBE,
                &id,
                Failure::new(
                    Code::InvalidRequest,
                    format!(
                        "the asset {asset_id} is {}, and transcription takes an audio file",
                        asset.kind
                    ),
                ),
            );
        }
        let thread_emit = emit.clone();
        let job = id.clone();
        let engine = crate::assets::Engine::Whisper;
        let lifecycle = self.lifecycle.map(|manager| (manager, crate::engine_lifecycle::Config::media(settings, engine)));
        let spawned = std::thread::Builder::new()
            .name(format!("ada-generate-{id}"))
            .spawn(move || {
                let (_lease, _) = match audio_ready(lifecycle, engine, &url, &model) {
                    Ok(ready) => ready,
                    Err(failure) => return refuse_named(&thread_emit, TRANSCRIBE, &job, failure),
                };
                match crate::assets::whisper_transcribe(crate::assets::WhisperInput {
                    url: &url,
                    path: &asset.path,
                    model: &model,
                }) {
                    Ok(text) => thread_emit(
                        TRANSCRIBE,
                        json!({"jobId": job, "assetId": asset.id, "text": text}),
                    ),
                    Err(failure) => {
                        let failure = call_failure(failure).with_url(&url);
                        refuse_named(&thread_emit, TRANSCRIBE, &job, failure);
                    }
                }
            });
        if let Err(error) = spawned {
            refuse_named(
                emit,
                TRANSCRIBE,
                &id,
                Failure::new(
                    Code::InvalidRequest,
                    format!("cannot start the transcription thread: {error}"),
                ),
            );
        }
    }
}

/// Removes the job from the registry when its thread ends, however it ends.
struct Registered {
    registry: Generator,
    id: String,
}

impl Drop for Registered {
    fn drop(&mut self) {
        self.registry.lock().remove(&self.id);
    }
}

fn refuse(emit: &Emit, job_id: &str, message: String) {
    let event = Event::Error {
        job_id: job_id.to_owned(),
        failure: Failure::new(Code::InvalidRequest, message),
        terminal: true,
    };
    emit(event.name(), event.data());
}

/// A refusal of one of the two audio commands, under that command's own event name.
fn refuse_named(emit: &Emit, name: &'static str, job_id: &str, failure: Failure) {
    let mut data = json!({
        "jobId": job_id,
        "code": failure.code.as_str(),
        "message": failure.message,
    });
    if let Some(url) = &failure.url {
        data["url"] = json!(url);
    }
    emit(name, data);
}

/// The trimmed job id, or the reason it cannot tag an answer.
fn job_id(value: &str) -> Result<String, String> {
    let id = value.trim().to_owned();
    if id.is_empty() || id.chars().count() > MAX_JOB_ID_CHARS {
        return Err(format!("jobId must be 1 to {MAX_JOB_ID_CHARS} characters"));
    }
    Ok(id)
}

/// The folder of the project a command names, resolved on the caller's thread.
fn folder_of(projects: &[Project], project_id: Option<&str>) -> Option<String> {
    project_id
        .and_then(|id| projects.iter().find(|project| project.id.as_str() == id))
        .map(|project| project.folder.clone())
}

/// `main.error.mediaEngineOff` (`src/shared/locales/en.ts:2702`) with the engine's label.
fn engine_off(engine: &str) -> String {
    format!("{engine} is off. Point it at your own process in Settings → Assets.")
}

/// The code a failed speech or transcription call reports.
fn audio_ready(
    lifecycle: Option<(&crate::engine_lifecycle::Lifecycle, crate::engine_lifecycle::Config)>,
    engine: crate::assets::Engine,
    url: &str,
    model: &str,
) -> Result<(Option<crate::engine_lifecycle::Lease>, Vec<String>), Failure> {
    if let Some((manager, config)) = lifecycle {
        let mut lease = manager.acquire(config, || false).map_err(|error| match error {
            crate::engine_lifecycle::AcquireError::Cancelled => Failure::new(Code::Cancelled, "ADA is closing"),
            crate::engine_lifecycle::AcquireError::Failed(reason) => Failure::new(Code::Unreachable, reason).with_url(url),
        })?;
        let choices = std::mem::take(&mut lease.choices);
        return Ok((Some(lease), choices));
    }
    let tested = crate::assets::engine_test_json(engine, url, model);
    if tested["ok"] != json!(true) {
        let reason = tested["error"].as_str().unwrap_or_default();
        return Err(Failure::new(Code::Unreachable, reason).with_url(url));
    }
    let choices = tested["choices"].as_array().into_iter().flatten()
        .filter_map(Value::as_str).map(str::to_owned).collect();
    Ok((None, choices))
}

fn call_failure(failure: crate::assets::CallFailure) -> Failure {
    use crate::assets::CallKind;
    let code = match failure.kind {
        CallKind::LocalOnly | CallKind::Read => Code::InvalidRequest,
        CallKind::NoVoice | CallKind::Http => Code::BadResponse,
        CallKind::TooLarge => Code::SaveRejected,
        CallKind::Unreachable => Code::Unreachable,
        CallKind::Save => Code::SaveFailed,
    };
    Failure::new(code, failure.message)
}

/// A trimmed optional recipe id with the legacy's cap (`api.ts:846-862`); an empty one counts as
/// absent, as [`RequestData::name`] and `sourceAssetId` already do.
fn bounded_id(field: &str, value: Option<&str>, max: usize) -> Result<Option<String>, String> {
    match value.map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) if value.chars().count() > max => Err(format!(
            "{field} must be 1 to {max} characters; it was {} characters",
            value.chars().count()
        )),
        Some(value) => Ok(Some(value.to_owned())),
        None => Ok(None),
    }
}

enum Outcome {
    Done {
        prompt_id: String,
        saved: save::Saved,
        asset: crate::library::Asset,
    },
    Cancelled,
}

/// Runs a job to its single terminal event.
fn run(job: &Job, cancel: &Receiver<()>, emit: &dyn Fn(Event)) {
    let terminal = match run_inner(job, cancel, emit) {
        Ok(Outcome::Done {
            prompt_id,
            saved,
            asset,
        }) => Event::Done {
            job_id: job.id.clone(),
            prompt_id,
            path: saved.path.to_string_lossy().into_owned(),
            bytes: saved.bytes,
            width: saved.width,
            height: saved.height,
            asset,
        },
        Ok(Outcome::Cancelled) => Event::Cancelled {
            job_id: job.id.clone(),
        },
        Err(failure) => Event::Error {
            job_id: job.id.clone(),
            failure,
            terminal: true,
        },
    };
    emit(terminal);
}

enum CancelResult {
    Cancelled,
    /// The job is in neither ComfyUI list: it ended, or never existed.
    NotInQueue,
    Failed(Failure),
}

fn run_inner(job: &Job, cancel: &Receiver<()>, emit: &dyn Fn(Event)) -> Result<Outcome, Failure> {
    if !job.engine.enabled {
        return Err(Failure::new(
            Code::EngineDisabled,
            "the ComfyUI engine is disabled in Settings, so nothing was sent",
        ));
    }
    if job.engine.url.is_empty() {
        return Err(Failure::new(
            Code::EngineDisabled,
            "the ComfyUI engine has no URL configured in Settings, so nothing was sent",
        ));
    }
    let destination = save::Destination::preflight(job.folder.as_deref())?;
    let client = comfy::Client::new(&job.engine.url)?;
    let mut graph = match &job.workflow {
        SelectedWorkflow::Catalog(entry) => {
            let mut graph = workflow::render(entry.template, &job.prompt, job.seed)?;
            workflow::fill_values(&mut graph, &job.values);
            graph
        }
        SelectedWorkflow::Saved(saved) => {
            workflow::render_saved(&saved.graph, &job.prompt, job.seed, &job.values)?
        }
    };
    // The legacy refuses a graph that draws from a picture when no source was given
    // (`src/main/core.ts:1128`, `mediaSourceNeeded`), rather than sending its placeholder name
    // and failing inside ComfyUI.
    if workflow::load_image_count(&graph) > 0 && job.source_asset_id.is_none() {
        return Err(Failure::new(
            Code::InvalidRequest,
            "this workflow draws from a source picture, and no sourceAssetId was given".to_owned(),
        ));
    }
    let _lease = if let Some(config) = &job.lifecycle {
        match crate::engine_lifecycle::shared().acquire(config.clone(), || cancel.try_recv().is_ok()) {
            Ok(lease) => Some(lease),
            Err(crate::engine_lifecycle::AcquireError::Cancelled) => return Ok(Outcome::Cancelled),
            Err(crate::engine_lifecycle::AcquireError::Failed(reason)) => {
                return Err(Failure::new(Code::Unreachable, reason).with_url(&job.engine.url));
            }
        }
    } else {
        None
    };
    if matches!(job.workflow, SelectedWorkflow::Catalog(entry) if entry.template == workflow::WAN_T2V) {
        let missing = comfy::validate(&graph, &client.object_info()?);
        if !missing.is_empty() {
            return Err(Failure::new(Code::WorkflowInvalid, missing.join(", ")));
        }
    }
    if let Some(source_id) = &job.source_asset_id {
        let asset = crate::library::find(destination.root(), source_id).ok_or_else(|| {
            Failure::new(
                Code::InvalidRequest,
                format!("no asset {source_id} in the project's media library"),
            )
        })?;
        if asset.kind != "image" {
            return Err(Failure::new(
                Code::InvalidRequest,
                format!(
                    "the source asset {} is {}, and a workflow source must be an image",
                    source_id, asset.kind
                ),
            ));
        }
        if workflow::load_image_count(&graph) == 0 {
            return Err(Failure::new(
                Code::WorkflowInvalid,
                "this workflow has no LoadImage node, so it cannot take a source image".to_owned(),
            ));
        }
        let uploaded = client.upload_image(&asset.path, &asset.name)?;
        workflow::apply_source(&mut graph, &uploaded);
    }
    if cancel.try_recv().is_ok() {
        return Ok(Outcome::Cancelled);
    }

    // ComfyUI and the local LLM cannot share this card: the legacy asks the LLM to unload before
    // the image takes it (`core.ts:1131`, `ensureVramForImage`). Best-effort: no driver, no
    // endpoint or no answer never stops the job.
    crate::assets::ensure_vram_for_image(&job.local_endpoint, IMAGE_VRAM_MIB);

    let prompt_id = client.submit(&graph)?;
    let started = Instant::now();
    emit(Event::Queued {
        job_id: job.id.clone(),
        prompt_id: prompt_id.clone(),
    });

    let mut cancel_asked = false;
    let mut cancel_unresolved = false;
    let image = loop {
        cancel_asked |= cancel.try_recv().is_ok();
        if cancel_asked {
            cancel_asked = false;
            match cancel_job(&client, &prompt_id) {
                CancelResult::Cancelled => return Ok(Outcome::Cancelled),
                CancelResult::NotInQueue => cancel_unresolved = true,
                CancelResult::Failed(failure) => emit(Event::Error {
                    job_id: job.id.clone(),
                    failure,
                    terminal: false,
                }),
            }
        }
        match client.history(&prompt_id)? {
            comfy::History::Done(image) => break image,
            comfy::History::Pending => {}
        }
        let place = client.place(&prompt_id)?;
        if cancel_unresolved && place == comfy::Place::Absent {
            cancel_unresolved = false;
            emit(Event::Error {
                job_id: job.id.clone(),
                failure: Failure::new(
                    Code::CancelFailed,
                    "the job is in neither ComfyUI's queue nor its history, so there was nothing to cancel",
                )
                .with_url(client.base()),
                terminal: false,
            });
        }
        let elapsed = started.elapsed();
        emit(Event::Progress {
            job_id: job.id.clone(),
            prompt_id: prompt_id.clone(),
            elapsed_ms: u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
            state: match place {
                comfy::Place::Running => Some("running"),
                comfy::Place::Queued(_) => Some("queued"),
                comfy::Place::Absent => None,
            },
            queue_position: match place {
                comfy::Place::Queued(position) => Some(position),
                _ => None,
            },
        });
        if elapsed >= job.timing.timeout {
            return Err(Failure::new(
                Code::Timeout,
                format!(
                    "ComfyUI at {} did not finish within {} s; the job may still be running there",
                    client.base(),
                    job.timing.timeout.as_secs()
                ),
            )
            .with_url(client.base()));
        }
        match cancel.recv_timeout(job.timing.poll) {
            Ok(()) => cancel_asked = true,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => std::thread::sleep(job.timing.poll),
        }
    };

    // The tray's `name` seeds the file name; without it the prompt does, as before. The name's
    // own extension is dropped because the workflow decides the container (a video is not `.png`).
    let base = match job.name.as_deref() {
        Some(name) => name.rsplit_once('.').map_or(name, |(stem, _)| stem),
        None => &job.prompt,
    };
    let saved = client.view(&image, |body| {
        destination.write_media(
            base,
            &save::stamp_now(),
            image.video_extension.as_deref(),
            body,
            &|error| client.io_failure(error),
        )
    })?;
    let asset = crate::library::asset_at(destination.root(), &saved.path).ok_or_else(|| {
        Failure::new(
            Code::SaveFailed,
            format!(
                "the saved file {} is not inside the project's media folders",
                saved.path.display()
            ),
        )
    })?;
    // The recipe is written before `done` is emitted, so a view that reacts to the event finds it.
    // A sidecar that cannot be written does not cost the person the picture: the asset stays
    // valid and the failure is only traced.
    let source_ids: Vec<String> = job.source_asset_id.iter().cloned().collect();
    if let Err(reason) = crate::recipe::write_generated(
        destination.root(),
        &asset.id,
        &crate::recipe::Generated {
            workflow_id: job.workflow.id(),
            workflow_label: job.workflow.label(),
            prompt: Some(job.prompt.as_str()).filter(|prompt| !prompt.is_empty()),
            seed: job.seed,
            source_ids: &source_ids,
            preset_id: job.preset_id.as_deref(),
            parent_id: job.parent_id.as_deref(),
            set_id: job.set_id.as_deref(),
        },
    ) {
        eprintln!("ADA: the recipe of asset {} was not written: {reason}", asset.id);
    }
    Ok(Outcome::Done {
        prompt_id,
        saved,
        asset,
    })
}

/// Interrupts a running job or removes a queued one. Success is ComfyUI's own `200`; any failure
/// is reported as it is and the job is left alone.
fn cancel_job(client: &comfy::Client, prompt_id: &str) -> CancelResult {
    let outcome = client.place(prompt_id).and_then(|place| match place {
        comfy::Place::Running => client.interrupt(prompt_id).map(|()| true),
        comfy::Place::Queued(_) => client.delete_queued(prompt_id).map(|()| true),
        comfy::Place::Absent => Ok(false),
    });
    match outcome {
        Ok(true) => CancelResult::Cancelled,
        Ok(false) => CancelResult::NotInQueue,
        Err(mut failure) => {
            failure.message = format!("cannot cancel: {}", failure.message);
            failure.code = Code::CancelFailed;
            CancelResult::Failed(failure)
        }
    }
}
