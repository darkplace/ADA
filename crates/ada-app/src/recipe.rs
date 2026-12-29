//! The recipe of a generated asset: how it was made, kept beside it in the project folder.
//!
//! The legacy store records every asset in a sidecar next to its file (`src/main/media/store.ts`,
//! `addGenerated`), so a build stays portable and every asset keeps its provenance. Here the
//! library walk owns the ids (the first 16 hex of SHA-256 over the path relative to the project,
//! see [`crate::library`]), so the sidecar is kept out of the media folders and inside the hidden
//! `.ada` directory the walk never enters:
//!
//! `<project folder>/.ada/media/<assetId>.json`
//!
//! Its content is the shape the legacy viewer reads (`AssetRecipe` in `src/shared/types.ts`):
//!
//! ```json
//! {
//!   "origin": "generated",
//!   "source": "local:comfyui:<workflow label>",
//!   "prompt": "…",                       // omitted when the job had no prompt
//!   "createdAt": 1763000000000,
//!   "recipe": {
//!     "presetId": "…",                   // omitted when no preset was used
//!     "workflowId": "raw-1024",
//!     "seed": "42",
//!     "prompt": "…",
//!     "sourceIds": ["…"],
//!     "parentId": "…",                   // omitted when absent
//!     "setId": "…",                      // omitted when absent
//!     "slice": { "left": 0, "top": 0, "right": 0, "bottom": 0 }   // only once reviewed
//!   },
//!   "licence": "…",                      // only when a provider declared one
//!   "credit": "…"                        // only when a provider declared one
//! }
//! ```
//!
//! A file imported from the build (see [`crate::builder::media`]) records its provenance in the
//! same folder: `{ "origin": "upload", "source": "<path relative to the project>", "sha256",
//! "createdAt", "taskId" }`. It carries no `recipe`, because it was not generated; the viewer then
//! says the asset has no recipe instead of drawing an invented one.
//!
//! Commands (a post: an action name and one camelCase JSON object; each answers with an event of
//! the same name from its own worker thread, so the UI thread only parses and spawns):
//!
//! * `assets.recipe` `{ projectId, assetId }` →
//!   `assets.recipe { projectId, assetId, recipe }` or
//!   `assets.recipe { projectId, assetId, reason }` when the project or the asset is not there, or
//!   the asset has no sidecar. An empty recipe is never invented.
//!
//! * `assets.slice.set` `{ projectId, assetId, slice: { left, top, right, bottom } }` →
//!   `assets.slice { projectId, assetId, recipe }` or
//!   `assets.slice { projectId, assetId, error }`. The insets are rounded and clamped at zero as
//!   the legacy does (`store.ts:137-154`); the picture itself is not cut.
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::library;

pub const COMMAND: &str = "assets.recipe";
pub const SLICE_SET: &str = "assets.slice.set";
/// The event of [`SLICE_SET`]; the read command answers under its own name.
pub const SLICE_EVENT: &str = "assets.slice";
pub const COMMANDS: [&str; 2] = [COMMAND, SLICE_SET];

/// The hidden directory, relative to the project folder, that holds the sidecars. Its first
/// component starts with `.`, so the library walk skips it and a sidecar is never listed as an
/// asset.
pub const DIR: [&str; 2] = [".ada", "media"];

/// What a generated asset was made with, before it becomes a sidecar.
pub struct Generated<'a> {
    /// The embedded workflow's id (`raw-1024`, `qwen-edit-2511`, …).
    pub workflow_id: &'a str,
    /// Its label, the name the legacy wrote into `source` (`local:comfyui:<name>`).
    pub workflow_label: &'a str,
    pub prompt: Option<&'a str>,
    /// The seed that was used: the one the person pinned or the one drawn for the job.
    pub seed: u64,
    /// The assets that fed this one, usually the reference picture.
    pub source_ids: &'a [String],
    pub preset_id: Option<&'a str>,
    pub parent_id: Option<&'a str>,
    pub set_id: Option<&'a str>,
}

/// Writes `<root>/.ada/media/<asset_id>.json` for a generation that just landed. The root is the
/// project folder, already canonical (see [`crate::media::save::Destination::root`]).
pub fn write_generated(root: &Path, asset_id: &str, input: &Generated<'_>) -> Result<(), String> {
    let mut recipe = json!({
        "workflowId": input.workflow_id,
        "seed": input.seed.to_string(),
        "sourceIds": input.source_ids,
    });
    if let Some(prompt) = input.prompt.filter(|prompt| !prompt.is_empty()) {
        recipe["prompt"] = json!(prompt);
    }
    if let Some(preset_id) = input.preset_id {
        recipe["presetId"] = json!(preset_id);
    }
    if let Some(parent_id) = input.parent_id {
        recipe["parentId"] = json!(parent_id);
    }
    if let Some(set_id) = input.set_id {
        recipe["setId"] = json!(set_id);
    }
    let mut sidecar = json!({
        "origin": "generated",
        "source": format!("local:comfyui:{}", input.workflow_label),
        "createdAt": now_ms(),
        "recipe": recipe,
    });
    if let Some(prompt) = input.prompt.filter(|prompt| !prompt.is_empty()) {
        sidecar["prompt"] = json!(prompt);
    }
    store(root, asset_id, &sidecar)
}

/// What an imported file came from, before it becomes a sidecar.
pub struct Imported<'a> {
    /// The original path, relative to the project folder and written with `/` separators.
    pub source: &'a str,
    /// The lowercase hex SHA-256 of the bytes that were copied.
    pub sha256: &'a str,
    /// The task the import was made for, when the post named one.
    pub task_id: Option<&'a str>,
}

/// Writes `<root>/.ada/media/<asset_id>.json` for a file imported from the build. The sidecar is
/// provenance only: no `recipe` is written, so the viewer never draws an invented one.
pub fn write_imported(root: &Path, asset_id: &str, input: &Imported<'_>) -> Result<(), String> {
    let mut sidecar = json!({
        "origin": "upload",
        "source": input.source,
        "sha256": input.sha256,
        "createdAt": now_ms(),
    });
    if let Some(task_id) = input.task_id {
        sidecar["taskId"] = json!(task_id);
    }
    store(root, asset_id, &sidecar)
}

/// What a paid provider made, before it becomes a sidecar: the provenance the legacy store wrote
/// for `addGenerated` input plus the hash and the price the table estimated.
pub struct Paid<'a> {
    /// The provider and model as the legacy wrote them (`elevenlabs:<model>:<voice>`, `higgsfield`).
    pub source: &'a str,
    /// `elevenlabs` or `higgsfield`.
    pub provider: &'a str,
    /// `speech`, `sfx`, `image` or `video`.
    pub kind: &'a str,
    /// The display name the legacy stored in the sidecar (`speech-…mp3`).
    pub name: &'a str,
    /// The file, relative to the project folder (`media/generated/…`).
    pub file: &'a str,
    /// SHA-256 of the bytes, lowercase hex: the legacy asset id was its first 16 characters.
    pub sha256: &'a str,
    /// What the call was estimated to cost, from the provider's own price table.
    pub usd: f64,
    pub prompt: Option<&'a str>,
    pub model: Option<&'a str>,
    pub voice: Option<&'a str>,
    /// Higgsfield's own model path, when the call went there.
    pub endpoint: Option<&'a str>,
}

/// Writes the sidecar of a file a paid provider returned. Same place and shape as
/// [`write_generated`], with the hash and the estimate the legacy `addGenerated` kept.
pub fn write_paid(root: &Path, asset_id: &str, input: &Paid<'_>) -> Result<(), String> {
    let mut recipe = json!({
        "provider": input.provider,
        "kind": input.kind,
        "file": input.file,
        "sha256": input.sha256,
        "usd": input.usd,
        "sourceIds": [],
    });
    if let Some(prompt) = input.prompt.filter(|prompt| !prompt.is_empty()) {
        recipe["prompt"] = json!(prompt);
    }
    if let Some(model) = input.model.filter(|model| !model.is_empty()) {
        recipe["model"] = json!(model);
    }
    if let Some(voice) = input.voice.filter(|voice| !voice.is_empty()) {
        recipe["voice"] = json!(voice);
    }
    if let Some(endpoint) = input.endpoint.filter(|endpoint| !endpoint.is_empty()) {
        recipe["endpoint"] = json!(endpoint);
    }
    let mut sidecar = json!({
        "origin": "generated",
        "source": input.source,
        "name": input.name,
        "sha256": input.sha256,
        "usd": input.usd,
        "createdAt": now_ms(),
        "recipe": recipe,
    });
    if let Some(prompt) = input.prompt.filter(|prompt| !prompt.is_empty()) {
        sidecar["prompt"] = json!(prompt);
    }
    store(root, asset_id, &sidecar)
}

/// Writes `<root>/.ada/media/<asset_id>.json` for a speech asset: the legacy's `addGenerated`
/// with the engine's own provenance (`local:piper:<voice>`, `engines.ts:121-126`). The recipe keeps
/// the voice that was really used, so the person can ask for the same one again.
pub fn write_speech(root: &Path, asset_id: &str, voice: &str, prompt: &str) -> Result<(), String> {
    let recipe = json!({
        "workflowId": "piper",
        "voice": voice,
        "prompt": prompt,
        "sourceIds": [],
    });
    let sidecar = json!({
        "origin": "generated",
        "source": format!("local:piper:{voice}"),
        "prompt": prompt,
        "createdAt": now_ms(),
        "recipe": recipe,
    });
    store(root, asset_id, &sidecar)
}

/// What an external Sculta MCP job produced, before it becomes a sidecar. The output is a file
/// generated by an external GPL-3.0-or-later tool installed by the person; ADA only stores the
/// asset, its hash, credit and licence and the recipe that reproduces it.
pub struct Sculta<'a> {
    /// Lowercase hex SHA-256 of the generated file.
    pub sha256: &'a str,
    /// The Sculta-Pipe script that was evaluated.
    pub script: &'a str,
    /// Lowercase hex SHA-256 of the script bytes.
    pub script_hash: &'a str,
    /// The requested output formats (`glb`, `png`, `svg`).
    pub formats: &'a [String],
    /// Render size in pixels.
    pub size: u32,
    /// Render view (`quad`, `front`, ...).
    pub view: &'a str,
}

/// Writes the sidecar of a file produced by the external `sculta-mcp` process. The provenance and
/// licence are recorded in the same sidecar the viewer reads; the tool itself is not bundled.
pub fn write_sculta(root: &Path, asset_id: &str, input: &Sculta<'_>) -> Result<(), String> {
    let recipe = json!({
        "workflowId": "sculta-mcp",
        "script": input.script,
        "scriptHash": input.script_hash,
        "formats": input.formats,
        "size": input.size,
        "view": input.view,
        "sourceIds": [],
    });
    let sidecar = json!({
        "origin": "generated",
        "source": "external:sculta-mcp:0.4.7",
        "sha256": input.sha256,
        "createdAt": now_ms(),
        "licence": "GPL-3.0-or-later",
        "credit": "Sculta (wrong-nebula/sculta)",
        "recipe": recipe,
    });
    store(root, asset_id, &sidecar)
}

/// The recipe of one library asset, when its sidecar exists and carries one. An imported file's
/// sidecar is all provenance, so it answers `None` like a missing sidecar; paid and local speech
/// sidecars carry a recipe and are returned.
pub fn read(root: &Path, asset_id: &str) -> Result<Option<Value>, String> {
    let Some(sidecar) = load(root, asset_id)? else {
        return Ok(None);
    };
    match sidecar.get("recipe") {
        Some(recipe @ Value::Object(_)) => Ok(Some(recipe.clone())),
        _ => Ok(None),
    }
}

/// Records the reviewed 9-slice insets, rounded and clamped at zero like `setMediaSlice`
/// (`store.ts:137-154`). The rest of the sidecar is left alone.
pub fn set_slice(root: &Path, asset_id: &str, insets: &[f64; 4]) -> Result<Value, String> {
    let rounded = [
        inset(insets[0])?,
        inset(insets[1])?,
        inset(insets[2])?,
        inset(insets[3])?,
    ];
    let mut sidecar = load(root, asset_id)?.ok_or_else(|| {
        format!("asset {asset_id} has no recipe to annotate: it is not a generated asset")
    })?;
    if !sidecar.get("recipe").is_some_and(Value::is_object) {
        sidecar["recipe"] = json!({ "workflowId": "", "sourceIds": [] });
    }
    sidecar["recipe"]["slice"] = json!({
        "left": rounded[0], "top": rounded[1], "right": rounded[2], "bottom": rounded[3],
    });
    store(root, asset_id, &sidecar)?;
    Ok(sidecar["recipe"].clone())
}

/// `Math.max(0, Math.round(value))` of the legacy. A non-finite number is refused, as the legacy
/// schema (`z.number().int()`) refuses it before it reaches the store.
fn inset(value: f64) -> Result<i64, String> {
    if !value.is_finite() {
        return Err("each slice inset must be a finite number".to_owned());
    }
    Ok((value.round() as i64).max(0))
}

fn validate_id(asset_id: &str) -> Result<(), String> {
    let lower_hex = asset_id.len() == library::ID_LEN
        && asset_id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    if lower_hex {
        Ok(())
    } else {
        Err(format!("{asset_id:?} is not a media asset id"))
    }
}

/// The sidecar folder, resolved inside the project folder. `create` makes it first; a read never
/// creates anything. A `.ada` swapped for a symlink that leaves the project is refused.
fn sidecar_dir(root: &Path, create: bool) -> Result<PathBuf, String> {
    let dir = DIR
        .iter()
        .fold(root.to_path_buf(), |path, part| path.join(part));
    if create {
        fs::create_dir_all(&dir)
            .map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
    }
    let resolved = fs::canonicalize(&dir)
        .map_err(|error| format!("cannot resolve {}: {error}", dir.display()))?;
    let base = fs::canonicalize(root)
        .map_err(|error| format!("cannot resolve the project folder: {error}"))?;
    if !resolved.starts_with(&base) {
        return Err(format!(
            "{} resolves to {}, outside the project folder",
            dir.display(),
            resolved.display()
        ));
    }
    Ok(resolved)
}

fn sidecar_path(root: &Path, asset_id: &str) -> Result<PathBuf, String> {
    validate_id(asset_id)?;
    Ok(sidecar_dir(root, true)?.join(format!("{asset_id}.json")))
}

/// Reads one full sidecar JSON (origin, prompt, licence, credit, recipe), `Ok(None)` when absent.
pub(crate) fn load_sidecar(root: &Path, asset_id: &str) -> Result<Option<Value>, String> {
    load(root, asset_id)
}

/// Reads one sidecar, `Ok(None)` when it simply is not there.
fn load(root: &Path, asset_id: &str) -> Result<Option<Value>, String> {
    validate_id(asset_id)?;
    let path = DIR
        .iter()
        .fold(root.to_path_buf(), |path, part| path.join(part))
        .join(format!("{asset_id}.json"));
    if !path.is_file() {
        return Ok(None);
    }
    // Resolve the directory only when a directory exists: a read must not create one.
    sidecar_dir(root, false)?;
    let body = fs::read_to_string(&path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let sidecar: Value = serde_json::from_str(&body)
        .map_err(|error| format!("cannot parse {}: {error}", path.display()))?;
    Ok(Some(sidecar))
}

fn store(root: &Path, asset_id: &str, sidecar: &Value) -> Result<(), String> {
    let path = sidecar_path(root, asset_id)?;
    let body = serde_json::to_vec_pretty(sidecar)
        .map_err(|error| format!("cannot encode the recipe of {asset_id}: {error}"))?;
    // Atomic private temp + sync + rename: a reader never sees half a sidecar and a failed write
    // leaves no temporary file behind.
    crate::platform::fs::write_atomic_private(&path, &body)
        .map_err(|error| format!("cannot write {}: {error}", path.display()))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// `assets.recipe` data.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadData {
    #[serde(default)]
    pub project_id: Value,
    pub asset_id: String,
}

/// `assets.slice.set` data.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SliceData {
    #[serde(default)]
    pub project_id: Value,
    pub asset_id: String,
    pub slice: SliceIn,
}

/// The four insets, as the legacy schema spells them (`api.ts:831-844`, `.strict()`).
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SliceIn {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

/// The recipe host: one worker thread per post, one lookup per project and asset at a time.
#[derive(Clone, Default)]
pub struct Host {
    busy: Arc<Mutex<HashSet<String>>>,
}

impl Host {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, HashSet<String>> {
        self.busy.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs one post off the UI thread. `folder` is the project's folder, already resolved by the
    /// shell; the answer comes through `deliver` with its own event name.
    pub fn start(
        &self,
        action: &'static str,
        data: Value,
        folder: Option<PathBuf>,
        deliver: impl FnOnce(&'static str, Value) + Send + 'static,
    ) -> bool {
        let key = format!(
            "{action}:{}:{}",
            data.get("projectId")
                .map(ToString::to_string)
                .unwrap_or_default(),
            data.get("assetId").and_then(Value::as_str).unwrap_or_default()
        );
        {
            let mut busy = self.lock();
            if !busy.insert(key.clone()) {
                return false;
            }
        }
        let flight = Flight {
            busy: self.busy.clone(),
            key: key.clone(),
        };
        let spawned = std::thread::Builder::new()
            .name(action.to_owned())
            .spawn(move || {
                let _flight = flight;
                let (name, reply) = reply_for(action, &data, folder.as_deref());
                deliver(name, reply);
            })
            .is_ok();
        if !spawned {
            self.lock().remove(&key);
        }
        spawned
    }
}

struct Flight {
    busy: Arc<Mutex<HashSet<String>>>,
    key: String,
}

impl Drop for Flight {
    fn drop(&mut self) {
        self.busy
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.key);
    }
}

fn reply_for(action: &'static str, data: &Value, folder: Option<&Path>) -> (&'static str, Value) {
    match action {
        COMMAND => (COMMAND, read_reply(data, folder)),
        SLICE_SET => (SLICE_EVENT, slice_reply(data, folder)),
        other => (
            action,
            json!({ "error": format!("unknown recipe command {other}") }),
        ),
    }
}

fn project_of(data: &Value) -> Value {
    data.get("projectId").cloned().unwrap_or(Value::Null)
}

fn asset_of(data: &Value) -> &str {
    data.get("assetId").and_then(Value::as_str).unwrap_or_default()
}

/// `assets.recipe`: the stored recipe of one asset of the project, never an invented one.
pub fn read_reply(data: &Value, folder: Option<&Path>) -> Value {
    let project_id = project_of(data);
    let failure = |asset_id: &str, reason: String| {
        json!({ "projectId": project_id.clone(), "assetId": asset_id, "reason": reason })
    };
    let post = match serde_json::from_value::<ReadData>(data.clone()) {
        Ok(post) => post,
        Err(error) => return failure(asset_of(data), format!("malformed {COMMAND}: {error}")),
    };
    let asset_id = post.asset_id.trim().to_owned();
    if asset_id.is_empty() {
        return failure("", "an asset id is required".to_owned());
    }
    let root = match library::usable_root(folder) {
        Ok(root) => root,
        Err(reason) => return failure(&asset_id, reason.to_owned()),
    };
    let Some(asset) = library::find(&root, &asset_id) else {
        return failure(
            &asset_id,
            format!("no asset {asset_id} in this project's media library"),
        );
    };
    match read(&root, &asset.id) {
        Ok(Some(recipe)) => {
            json!({ "projectId": project_id.clone(), "assetId": asset.id, "recipe": recipe })
        }
        Ok(None) => failure(
            &asset.id,
            format!("the asset {} has no recipe", asset.id),
        ),
        Err(reason) => failure(&asset.id, reason),
    }
}

/// `assets.slice.set`: the reviewed insets, written into the sidecar's recipe.
pub fn slice_reply(data: &Value, folder: Option<&Path>) -> Value {
    let project_id = project_of(data);
    let failure = |asset_id: &str, reason: String| {
        json!({ "projectId": project_id.clone(), "assetId": asset_id, "error": reason })
    };
    let post = match serde_json::from_value::<SliceData>(data.clone()) {
        Ok(post) => post,
        Err(error) => return failure(asset_of(data), format!("malformed {SLICE_SET}: {error}")),
    };
    let asset_id = post.asset_id.trim().to_owned();
    if asset_id.is_empty() {
        return failure("", "an asset id is required".to_owned());
    }
    let root = match library::usable_root(folder) {
        Ok(root) => root,
        Err(reason) => return failure(&asset_id, reason.to_owned()),
    };
    let Some(asset) = library::find(&root, &asset_id) else {
        return failure(
            &asset_id,
            format!("no asset {asset_id} in this project's media library"),
        );
    };
    let insets = [
        post.slice.left,
        post.slice.top,
        post.slice.right,
        post.slice.bottom,
    ];
    match set_slice(&root, &asset.id, &insets) {
        Ok(recipe) => {
            json!({ "projectId": project_id.clone(), "assetId": asset.id, "recipe": recipe })
        }
        Err(reason) => failure(&asset.id, reason),
    }
}

