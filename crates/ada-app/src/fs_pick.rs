//! System file dialogs and plain-text writes. The views post:
//!
//! * `ada.fs.pickSave` `{ title?, suggestedName?, filters? }`: the XDG portal's save dialog.
//!   `filters` is a list of extensions (`["md", "txt"]`, no dot) shown as `*.md` style filters.
//! * `ada.fs.pickFile` `{ title?, multiple?, directory?, filters? }`: the portal's open dialog.
//!   `filters` is a list of extensions (`["json"]`, no dot), the same way the save dialog takes
//!   them.
//! * `ada.fs.writeText` `{ token, text }`: consumes a save token and atomically writes UTF-8.
//! * `ada.fs.readText` `{ token }`: consumes an open token (`ada.fs.pickFile`) and reads UTF-8
//!   (up to 2 MiB, regular file only, `O_NOFOLLOW`), answering with `ada.fs.read`
//!   `{ token, ok, text?, error? }`.
//!
//! Dialogs answer with `ada.fs.picked`, `{ action, ok, paths, files, token, tokens, cancelled, error? }`:
//! `files` matches paths in order with `{ path, name, size }`; size is bytes from metadata,
//! or null when metadata is unavailable (including a new save destination).
//! `token` authorizes the first path, `tokens` matches the paths in order. Grants are purpose-bound
//! and expire after ten minutes. No tokens are issued on cancellation or error.
//! cancelling is `ok: true, cancelled: true, paths: []`; a missing portal or a failed dialog is
//! `ok: false` with the reason in `error`. A write answers with `ada.fs.written`,
//! `{ path, ok, error? }`.
//!
//! The portal runs on its own thread (`futures_executor::block_on`) and so does the write, so the
//! event thread never waits for a person or a disk. Like `ada.fs.openPath` none of this touches the
//! snapshot revision. Nothing is written until a path has been validated, and no directory is
//! created: the dialog already asked the person to confirm the file.
use std::{
    collections::HashMap,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    thread,
    time::{Duration, Instant},
};

use serde::Deserialize;
use serde_json::{Value, json};

pub const PICK_SAVE: &str = "ada.fs.pickSave";
pub const PICK_FILE: &str = "ada.fs.pickFile";
pub const WRITE: &str = "ada.fs.writeText";
pub const READ: &str = "ada.fs.readText";
/// `ada.fs.pickFolder` `{ requestId?, title? }`: the portal's folder dialog, answered with the
/// `ada.fs.pickFolder` event `{ requestId?, path: string | null, error? }`. Cancelling is
/// `path: null` without an error; a missing portal or a failed dialog carries the reason in
/// `error`. It is not in [`COMMANDS`]: the shell registers it next to them.
pub const PICK_FOLDER: &str = "ada.fs.pickFolder";
pub const TASK_ATTACHMENT_SAVE: &str = "ada.task.attachment.save";
pub const REPLY: &str = "ada.fs.picked";
pub const WRITTEN: &str = "ada.fs.written";
pub const READ_REPLY: &str = "ada.fs.read";

/// Every post, for the registration in the NSH host.
pub const COMMANDS: [&str; 4] = [PICK_SAVE, PICK_FILE, WRITE, READ];

/// How a worker thread hands a host event back to the shell.
pub type Emit = Arc<dyn Fn(&'static str, Value) + Send + Sync>;

/// `ada.fs.pickSave` data.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SaveRequest {
    title: Option<String>,
    suggested_name: Option<String>,
    #[serde(default)]
    filters: Vec<String>,
}

/// `ada.fs.pickFile` data.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenRequest {
    title: Option<String>,
    #[serde(default)]
    multiple: bool,
    #[serde(default)]
    directory: bool,
    #[serde(default)]
    filters: Vec<String>,
}

/// `ada.fs.pickFolder` data.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FolderRequest {
    request_id: Option<Value>,
    title: Option<String>,
}

/// `ada.fs.writeText` data.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteRequest {
    token: String,
    text: String,
}

/// `ada.fs.readText` data.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadRequest {
    token: String,
}

/// `ada.task.attachment.save` data.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TaskAttachmentSaveRequest {
    task_id: String,
    text: String,
}

const TTL: Duration = Duration::from_secs(600);
pub const MAX_TEXT: usize = 10 * 1024 * 1024;
pub const MAX_READ_TEXT: usize = 2 * 1024 * 1024;
struct Grant {
    path: PathBuf,
    at: Instant,
    action: String,
}
static GRANTS: OnceLock<Mutex<HashMap<String, Grant>>> = OnceLock::new();
fn grants() -> &'static Mutex<HashMap<String, Grant>> {
    GRANTS.get_or_init(Mutex::default)
}

fn issue(action: &str, path: PathBuf) -> String {
    let token = uuid::Uuid::new_v4().to_string();
    let mut grants = grants().lock().unwrap_or_else(|e| e.into_inner());
    grants.retain(|_, grant| grant.at.elapsed() < TTL);
    grants.insert(
        token.clone(),
        Grant {
            path,
            at: Instant::now(),
            action: action.into(),
        },
    );
    token
}

pub(crate) fn consume(token: &str, action: &str) -> Result<PathBuf, String> {
    let grant = grants()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(token)
        .ok_or("Unknown or consumed picker token")?;
    if grant.at.elapsed() >= TTL || grant.action != action {
        return Err("Expired or wrong-purpose picker token".into());
    }
    Ok(grant.path)
}

/// A validated dialog request, what the portal is asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dialog {
    Save {
        title: Option<String>,
        suggested_name: Option<String>,
        /// Extensions without the dot.
        filters: Vec<String>,
    },
    Open {
        title: Option<String>,
        multiple: bool,
        directory: bool,
        /// Extensions without the dot.
        filters: Vec<String>,
    },
}

/// What the portal can end with other than files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    Cancelled,
    /// No portal, no session bus, or the dialog failed; the text is shown to the person.
    Unavailable(String),
}

/// Why a request did not produce paths.
#[derive(Debug, thiserror::Error)]
pub enum PickError {
    #[error("Malformed request: {0}")]
    Malformed(String),
    #[error("Not a file the system can use: {0}")]
    BadUri(String),
    #[error("The dialog returned no file.")]
    NoFile,
    #[error("Unknown file request: {0}")]
    Unknown(String),
    #[error("Cannot start the dialog: {0}")]
    Thread(io::Error),
    #[error("{0}")]
    Portal(String),
    #[error("The dialog was cancelled.")]
    Cancelled,
}

impl From<Failure> for PickError {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Cancelled => Self::Cancelled,
            Failure::Unavailable(reason) => Self::Portal(reason),
        }
    }
}

impl Dialog {
    /// Parses and validates the data of `ada.fs.pickSave` or `ada.fs.pickFile`.
    pub fn parse(action: &str, data: &Value) -> Result<Self, PickError> {
        let malformed = |error: serde_json::Error| PickError::Malformed(error.to_string());
        match action {
            PICK_SAVE => {
                let request: SaveRequest =
                    serde_json::from_value(data.clone()).map_err(malformed)?;
                if let Some(name) = request.suggested_name.as_deref()
                    && (name.trim().is_empty() || name.contains(['/', '\\', '\0']))
                {
                    return Err(PickError::Malformed(
                        "suggestedName must be a file name, not a path.".into(),
                    ));
                }
                bare_extensions(&request.filters)?;
                Ok(Self::Save {
                    title: request.title,
                    suggested_name: request.suggested_name,
                    filters: request.filters,
                })
            }
            PICK_FILE => {
                let request: OpenRequest =
                    serde_json::from_value(data.clone()).map_err(malformed)?;
                bare_extensions(&request.filters)?;
                Ok(Self::Open {
                    title: request.title,
                    multiple: request.multiple,
                    directory: request.directory,
                    filters: request.filters,
                })
            }
            other => Err(PickError::Unknown(other.to_owned())),
        }
    }
}

/// A filter is a bare extension: no dot, no glob and no path. `*.md` is built from it.
fn bare_extensions(filters: &[String]) -> Result<(), PickError> {
    match filters
        .iter()
        .find(|ext| ext.is_empty() || !ext.chars().all(|c| c.is_ascii_alphanumeric()))
    {
        Some(bad) => Err(PickError::Malformed(format!(
            "filter {bad:?} is not a bare extension."
        ))),
        None => Ok(()),
    }
}

/// Percent-decodes the path of a `file://` URI. Accepts an empty or `localhost` authority; any
/// other host, a missing leading `/`, a broken `%XX` or bytes that are not UTF-8 are refused.
pub fn uri_to_path(uri: &str) -> Result<String, PickError> {
    let bad = |why: &str| PickError::BadUri(format!("{uri} ({why})"));
    let rest = uri
        .strip_prefix("file://")
        .ok_or_else(|| bad("not a file:// URI"))?;
    let path = match rest.find('/') {
        Some(0) => rest,
        Some(at) if &rest[..at] == "localhost" => &rest[at..],
        Some(_) => return Err(bad("remote host")),
        None => return Err(bad("no path")),
    };
    // A query or fragment is not part of a portal's file URI.
    let path = path.split(['?', '#']).next().unwrap_or(path);
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let hex = bytes
                .get(at + 1..at + 3)
                .ok_or_else(|| bad("broken %-escape"))?;
            let hex = std::str::from_utf8(hex).map_err(|_| bad("broken %-escape"))?;
            let byte = u8::from_str_radix(hex, 16).map_err(|_| bad("broken %-escape"))?;
            out.push(byte);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).map_err(|_| bad("not UTF-8"))
}

/// The portal's answer to a dialog: its URIs as paths. An empty answer is an error, not a cancel.
pub fn paths_from_uris(uris: &[String]) -> Result<Vec<String>, PickError> {
    if uris.is_empty() {
        return Err(PickError::NoFile);
    }
    uris.iter().map(|uri| uri_to_path(uri)).collect()
}

/// `{ action, ok, paths, files, cancelled, error? }`.
pub fn reply(action: &str, result: Result<Vec<String>, PickError>) -> Value {
    match result {
        Ok(paths) => {
            let files: Vec<_> = paths
                .iter()
                .map(|path| {
                    let selected = Path::new(path);
                    json!({
                        "path": path,
                        "name": selected.file_name().unwrap_or_default().to_string_lossy(),
                        "size": selected.metadata().ok().map(|metadata| metadata.len()),
                    })
                })
                .collect();
            let tokens: Vec<_> = paths
                .iter()
                .map(|path| issue(action, PathBuf::from(path)))
                .collect();
            json!({ "action": action, "ok": true, "paths": paths, "files": files, "cancelled": false, "token": tokens.first(), "tokens": tokens })
        }
        Err(PickError::Cancelled) => {
            json!({ "action": action, "ok": true, "paths": [], "files": [], "cancelled": true })
        }
        Err(error) => json!({
            "action": action,
            "ok": false,
            "paths": [],
            "files": [],
            "cancelled": false,
            "error": error.to_string(),
        }),
    }
}

/// Parses `data`, asks `portal` for the dialog's URIs and builds the reply. `portal` is [`portal`]
/// in the shell; tests give it one that never opens a window.
pub fn run(
    action: &str,
    data: &Value,
    portal: impl FnOnce(&Dialog) -> Result<Vec<String>, Failure>,
) -> Value {
    let result = Dialog::parse(action, data).and_then(|dialog| {
        let uris = portal(&dialog).map_err(PickError::from)?;
        paths_from_uris(&uris)
    });
    reply(action, result)
}

/// Maps what the portal crate reports to what the reply needs.
#[cfg(target_os = "linux")]
pub fn failure(error: ashpd::Error) -> Failure {
    match error {
        ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled) => Failure::Cancelled,
        ashpd::Error::PortalNotFound(interface) => Failure::Unavailable(format!(
            "The file dialog is not available: no portal provides {interface}."
        )),
        other => Failure::Unavailable(format!("The file dialog failed: {other}")),
    }
}

/// The real dialog: blocks until the person answers, so it is only ever called from a worker thread.
#[cfg(target_os = "linux")]
pub fn portal(dialog: &Dialog) -> Result<Vec<String>, Failure> {
    use ashpd::desktop::file_chooser::{FileFilter, SelectedFiles};

    futures_executor::block_on(async {
        let selected = match dialog {
            Dialog::Save {
                title,
                suggested_name,
                filters,
            } => SelectedFiles::save_file()
                .title(title.as_deref())
                .current_name(suggested_name.as_deref())
                .filters(
                    filters
                        .iter()
                        .map(|ext| FileFilter::new(&format!("*.{ext}")).glob(&format!("*.{ext}"))),
                )
                .send()
                .await?
                .response()?,
            Dialog::Open {
                title,
                multiple,
                directory,
                filters,
            } => SelectedFiles::open_file()
                .title(title.as_deref())
                .multiple(*multiple)
                .directory(*directory)
                .filters(
                    filters
                        .iter()
                        .map(|ext| FileFilter::new(&format!("*.{ext}")).glob(&format!("*.{ext}"))),
                )
                .send()
                .await?
                .response()?,
        };
        Ok::<_, ashpd::Error>(
            selected
                .uris()
                .iter()
                .map(|uri| uri.as_str().to_owned())
                .collect(),
        )
    })
    .map_err(failure)
}

/// The real dialog on non-Linux platforms (macOS `osascript`, Windows PowerShell).
#[cfg(not(target_os = "linux"))]
pub fn portal(dialog: &Dialog) -> Result<Vec<String>, Failure> {
    let outcome = match dialog {
        Dialog::Save {
            title,
            suggested_name,
            filters,
        } => crate::platform::desktop::native_save_pick(
            title.as_deref().unwrap_or("Save"),
            suggested_name.as_deref(),
            filters,
        ),
        Dialog::Open {
            title,
            multiple,
            directory,
            ..
        } => crate::platform::desktop::native_file_pick(
            title.as_deref().unwrap_or("Open"),
            *directory,
            *multiple,
            None,
        ),
    };
    match outcome {
        crate::platform::desktop::NativePickOutcome::Selected(paths) => Ok(paths
            .into_iter()
            .filter_map(|p| url::Url::from_file_path(p).ok().map(|u| u.to_string()))
            .collect()),
        crate::platform::desktop::NativePickOutcome::Cancelled => Err(Failure::Cancelled),
        crate::platform::desktop::NativePickOutcome::Unavailable(msg) => {
            Err(Failure::Unavailable(msg))
        }
    }
}

/// Builds the `ada.fs.pickFolder` event: `{ requestId?, path, error? }`.
fn folder_event(request_id: Option<&Value>, outcome: Result<String, PickError>) -> Value {
    let mut event = match outcome {
        Ok(path) => json!({ "path": path }),
        Err(PickError::Cancelled) => json!({ "path": null }),
        Err(error) => json!({ "path": null, "error": error.to_string() }),
    };
    if let Some(id) = request_id.filter(|id| !id.is_null()) {
        event["requestId"] = id.clone();
    }
    event
}

/// Parses `data`, asks `portal` for one folder and builds the `ada.fs.pickFolder` event. `portal`
/// is [`portal`] in the shell; tests give it one that never opens a window.
pub fn run_folder(
    data: &Value,
    portal: impl FnOnce(&Dialog) -> Result<Vec<String>, Failure>,
) -> Value {
    let request_id = data.get("requestId");
    let outcome = serde_json::from_value::<FolderRequest>(data.clone())
        .map_err(|error| PickError::Malformed(error.to_string()))
        .and_then(|request| {
            let dialog = Dialog::Open {
                title: request.title,
                multiple: false,
                directory: true,
                filters: Vec::new(),
            };
            let uris = portal(&dialog).map_err(PickError::from)?;
            let path = paths_from_uris(&uris)?
                .into_iter()
                .next()
                .ok_or(PickError::NoFile)?;
            if !Path::new(&path).is_dir() {
                return Err(PickError::Malformed(format!("{path} is not a folder.")));
            }
            Ok(path)
        });
    folder_event(request_id, outcome)
}

/// Validates and performs `ada.fs.writeText`: a single-use save token, then [`write_selected`].
pub fn write_text(data: &Value) -> Value {
    let mut path = None;
    let result = serde_json::from_value::<WriteRequest>(data.clone())
        .map_err(|error| format!("Malformed request: {error}"))
        .and_then(|request| {
            let selected = consume(&request.token, PICK_SAVE)?;
            path = Some(selected.clone());
            write_selected(&selected, &request.text)
        });
    match result {
        Ok(()) => json!({ "path": path, "ok": true }),
        Err(error) => json!({ "path": path, "ok": false, "error": error }),
    }
}

/// Writes `text` to a path the person already confirmed (a save dialog or an export flow, so no
/// token is consumed): at most [`MAX_TEXT`], atomically and without creating parent directories.
/// Every failure is the literal `Cannot write <path>: <reason>`.
pub(crate) fn write_selected(path: &Path, text: &str) -> Result<(), String> {
    if text.len() > MAX_TEXT {
        return Err("Text exceeds 10 MB".into());
    }
    atomic_write(path, text.as_bytes())
        .map_err(|e| format!("Cannot write {}: {e}", path.display()))
}

/// Validates and performs `ada.fs.readText`: consumes a single-use open token (`ada.fs.pickFile`),
/// opens the selected regular file with `O_NOFOLLOW`, and reads at most 2 MiB of UTF-8 text.
pub fn read_text(data: &Value) -> Value {
    let token = data
        .get("token")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let result = serde_json::from_value::<ReadRequest>(data.clone())
        .map_err(|error| format!("Malformed request: {error}"))
        .and_then(|request| {
            let selected = consume(&request.token, PICK_FILE)?;
            safe_read_utf8(&selected, MAX_READ_TEXT)
                .map_err(|e| format!("Cannot read {}: {e}", selected.display()))
        });
    match result {
        Ok(text) => json!({ "token": token, "ok": true, "text": text }),
        Err(error) => json!({ "token": token, "ok": false, "error": error }),
    }
}

fn safe_read_utf8(path: &Path, max_bytes: usize) -> io::Result<String> {
    crate::platform::fs::safe_read_regular_utf8(path, max_bytes).map_err(|e| {
        if e.to_string() == "File exceeds size limit" {
            io::Error::other("File exceeds 2 MB")
        } else {
            e
        }
    })
}

fn atomic_write(path: &Path, text: &[u8]) -> io::Result<()> {
    crate::platform::fs::atomic_write_regular(path, text, ".ada-save-")
}

/// Confines and writes a pasted attachment under `<project>/.ada/attachments/paste-<uuid>.txt`
/// (`0o700` directories, `0o600` UTF-8 file, bounded by [`ada_domain::MAX_ATTACHMENT_SIZE`]).
pub fn save_task_attachment(project_folder: &Path, task_id: &str, text: &str) -> Value {
    match save_task_attachment_inner(project_folder, text) {
        Ok((path, name, size)) => json!({
            "taskId": task_id,
            "ok": true,
            "file": {
                "path": path.to_string_lossy(),
                "name": name,
                "size": size,
            }
        }),
        Err(error) => json!({
            "taskId": task_id,
            "ok": false,
            "error": error,
        }),
    }
}

fn save_task_attachment_inner(
    project_folder: &Path,
    text: &str,
) -> Result<(PathBuf, String, u64), String> {
    let bytes = text.as_bytes();
    let size = bytes.len() as u64;
    if size > ada_domain::MAX_ATTACHMENT_SIZE {
        return Err("Attachment exceeds 50 MB".into());
    }
    if !project_folder.is_absolute() {
        return Err("Project folder must be an absolute path".into());
    }
    let root = project_folder
        .canonicalize()
        .map_err(|e| format!("Project folder is unavailable: {e}"))?;
    let root_meta = std::fs::metadata(&root)
        .map_err(|e| format!("Project folder cannot be inspected: {e}"))?;
    if !root_meta.is_dir() {
        return Err("Project folder is not a directory".into());
    }
    let name = format!("paste-{}.txt", uuid::Uuid::new_v4());
    let (mut file, path) =
        crate::platform::fs::create_confined_nested_file(&root, &[".ada", "attachments"], &name)
            .map_err(|e| format!("Cannot create attachment file: {e}"))?;
    crate::platform::fs::set_private_file_mode(&path)
        .map_err(|e| format!("Cannot set attachment permissions: {e}"))?;
    file.write_all(bytes)
        .map_err(|e| format!("Cannot write attachment: {e}"))?;
    file.sync_all()
        .map_err(|e| format!("Cannot flush attachment: {e}"))?;
    Ok((path, name, size))
}

/// Resolves `taskId` against `database_path` and saves `text` under its project's
/// `.ada/attachments/` directory.
pub fn save_task_attachment_from_store(database_path: &Path, data: &Value) -> Value {
    let fallback_id = data
        .get("taskId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let request = match serde_json::from_value::<TaskAttachmentSaveRequest>(data.clone()) {
        Ok(request) => request,
        Err(error) => {
            return json!({
                "taskId": fallback_id,
                "ok": false,
                "error": format!("Malformed request: {error}"),
            });
        }
    };
    let task_id = match ada_domain::TaskId::new(&request.task_id) {
        Ok(id) => id,
        Err(error) => {
            return json!({
                "taskId": request.task_id,
                "ok": false,
                "error": error.to_string(),
            });
        }
    };
    let store = match ada_store::Store::open(database_path) {
        Ok(store) => store,
        Err(error) => {
            return json!({
                "taskId": task_id.as_str(),
                "ok": false,
                "error": error.to_string(),
            });
        }
    };
    let task = match store.tasks().get(&task_id) {
        Ok(Some(task)) => task,
        Ok(None) => {
            return json!({
                "taskId": task_id.as_str(),
                "ok": false,
                "error": "Task does not exist",
            });
        }
        Err(error) => {
            return json!({
                "taskId": task_id.as_str(),
                "ok": false,
                "error": error.to_string(),
            });
        }
    };
    let project = match store.projects().get(&task.project_id) {
        Ok(Some(project)) => project,
        Ok(None) => {
            return json!({
                "taskId": task_id.as_str(),
                "ok": false,
                "error": "Project does not exist",
            });
        }
        Err(error) => {
            return json!({
                "taskId": task_id.as_str(),
                "ok": false,
                "error": error.to_string(),
            });
        }
    };
    save_task_attachment(Path::new(&project.folder), task_id.as_str(), &request.text)
}

/// Runs `ada.task.attachment.save` on a background thread and emits `ada.task.attachment.save`.
pub fn handle_task_attachment_save(database_path: PathBuf, data: Value, emit: Emit) {
    let fallback_id = data
        .get("taskId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let worker = emit.clone();
    let spawned = thread::Builder::new()
        .name("ada-task-attachment-save".into())
        .spawn(move || {
            let reply = save_task_attachment_from_store(&database_path, &data);
            worker(TASK_ATTACHMENT_SAVE, reply);
        });
    if let Err(error) = spawned {
        emit(
            TASK_ATTACHMENT_SAVE,
            json!({
                "taskId": fallback_id,
                "ok": false,
                "error": format!("Cannot start attachment save thread: {error}"),
            }),
        );
    }
}

/// The shell's entry point. Every post is answered through `emit` from its own thread: the dialog
/// reply is `ada.fs.picked`, the write reply is `ada.fs.written`. Anything else is refused.
pub fn handle(action: &'static str, data: Value, emit: Emit) {
    let data_request_id = data.get("requestId").cloned();
    let data_token = data
        .get("token")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let job: Box<dyn FnOnce() -> (&'static str, Value) + Send> = match action {
        PICK_SAVE | PICK_FILE => Box::new(move || (REPLY, run(action, &data, portal))),
        PICK_FOLDER => Box::new(move || (PICK_FOLDER, run_folder(&data, portal))),
        WRITE => Box::new(move || (WRITTEN, write_text(&data))),
        READ => Box::new(move || (READ_REPLY, read_text(&data))),
        other => {
            emit(
                REPLY,
                reply(other, Err(PickError::Unknown(other.to_owned()))),
            );
            return;
        }
    };
    let worker = emit.clone();
    let spawned = thread::Builder::new()
        .name("ada-fs-pick".into())
        .spawn(move || {
            let (name, value) = job();
            worker(name, value);
        });
    if let Err(error) = spawned {
        let error = PickError::Thread(error);
        if action == PICK_FOLDER {
            emit(
                PICK_FOLDER,
                folder_event(data_request_id.as_ref(), Err(error)),
            );
        } else if action == WRITE {
            let path = None::<&str>;
            emit(
                WRITTEN,
                json!({ "path": path, "ok": false, "error": error.to_string() }),
            );
        } else if action == READ {
            emit(
                READ_REPLY,
                json!({ "token": data_token, "ok": false, "error": error.to_string() }),
            );
        } else {
            emit(REPLY, reply(action, Err(error)));
        }
    }
}


