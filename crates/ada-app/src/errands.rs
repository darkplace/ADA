//! Project errands: long-running shell commands that live in `<project.folder>/.ada/encargos/<id>/`.
//!
//! Each errand is a folder with `errand.json` (definition and last state) and `output.log`
//! (stdout + stderr written directly by the child, bounded to [`MAX_LOG_BYTES`]). Posts from the
//! views are handled on a worker thread and answered with an event of the same name carrying
//! `requestId` and `ok`/`error`:
//!
//! * `ada.errand.list { requestId, projectId }` -> `{ requestId, ok, projectId, errands }`. Lists
//!   the project's errands and re-adopts any live process whose saved pid still matches the saved
//!   command line. A saved errand is never started automatically.
//! * `ada.errand.save { requestId, projectId, id?, title, command, restart?, everySeconds? }` ->
//!   `{ requestId, ok, errand }`. Validates id (`[a-z0-9][a-z0-9-]{0,31}`, no traversal), title
//!   (1..80), command (1..65536 bytes) and the restart policy/interval. If the errand is running it
//!   is stopped before saving.
//! * `ada.errand.start { requestId, projectId, id }` -> idempotent when already running.
//! * `ada.errand.stop { requestId, projectId, id }` -> stops the process group (SIGTERM, up to 3 s
//!   grace, then SIGKILL) and marks the stop explicit so no restart policy applies; idempotent.
//! * `ada.errand.restart { requestId, projectId, id }` -> stop + start.
//! * `ada.errand.delete { requestId, projectId, id }` -> stop and remove only that errand's folder.
//! * `ada.errand.log { requestId, projectId, id, offset? }` -> `{ requestId, ok, text, offset,
//!   size, truncated, running }`; reads at most [`LOG_READ_MAX`] bytes from `offset`.
//!
//! Spontaneous event (no request): `ada.errand.changed { projectId, id, status }` on start, stop,
//! exit and restart, and at most once per second while new output arrives.
//!
//! The child runs in its own process group/session (`setsid` on Linux through
//! [`crate::platform::process::new_session_command`], `process_group(0)` on other Unix, a new
//! process group without a console on Windows), with `stdin` null and stdout/stderr appended to
//! `output.log`. It keeps running when ADA closes; closing ADA never kills errands. A monitor
//! thread per errand waits for the child (or polls a re-adopted pid) and applies the restart policy
//! (`never`, `on-failure`, `always`) with `everySeconds` and exponential backoff (2, 4, 8..60 s).
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const LIST: &str = "ada.errand.list";
pub const SAVE: &str = "ada.errand.save";
pub const START: &str = "ada.errand.start";
pub const STOP: &str = "ada.errand.stop";
pub const RESTART: &str = "ada.errand.restart";
pub const DELETE: &str = "ada.errand.delete";
pub const LOG: &str = "ada.errand.log";
pub const COMMANDS: [&str; 7] = [LIST, SAVE, START, STOP, RESTART, DELETE, LOG];
pub const CHANGED: &str = "ada.errand.changed";

/// The largest `output.log` kept between runs; a larger file is trimmed to its tail before start.
pub const MAX_LOG_BYTES: u64 = 512 * 1024;
/// How much of the tail is kept when trimming `output.log`.
pub const TRIM_KEEP: u64 = 256 * 1024;
/// Largest chunk returned by one `ada.errand.log` call.
pub const LOG_READ_MAX: usize = 32 * 1024;

/// Event emitter supplied by the shell (sends to the views without blocking the UI thread).
pub type Emit = Arc<dyn Fn(&'static str, Value) + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RestartPolicy {
    Never,
    OnFailure,
    Always,
}

impl Default for RestartPolicy {
    fn default() -> Self {
        Self::Never
    }
}

fn default_schema() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrandFile {
    #[serde(default = "default_schema")]
    pub schema: u32,
    pub id: String,
    pub title: String,
    pub command: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub restart: RestartPolicy,
    #[serde(default)]
    pub every_seconds: Option<u64>,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub runs: u64,
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default)]
    pub process_start: Option<String>,
    #[serde(default)]
    pub started_at: i64,
    #[serde(default)]
    pub last_exit: Option<i32>,
    #[serde(default)]
    pub last_exit_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrandView {
    #[serde(flatten)]
    pub errand: ErrandFile,
    pub status: &'static str,
    pub log_path: String,
}

struct Control {
    key: String,
    folder: PathBuf,
    id: String,
    stop: AtomicBool,
    deleted: AtomicBool,
    pid: AtomicU32,
    monitor: AtomicBool,
    last_emit_ms: AtomicI64,
    lock: Mutex<()>,
    emit: Mutex<Option<Emit>>,
    project_id: Mutex<String>,
}

impl Control {
    fn attach(&self, project_id: &str, emit: &Emit) {
        *lock(&self.project_id) = project_id.to_owned();
        *lock(&self.emit) = Some(emit.clone());
    }

    /// Emits `ada.errand.changed`. State transitions pass `force = true` and always go out;
    /// output notifications pass `force = false` and are throttled to at most one per second.
    fn changed(&self, status: &'static str, force: bool) -> bool {
        let now = now_ms();
        if !force {
            let last = self.last_emit_ms.load(Ordering::SeqCst);
            if now.saturating_sub(last) < 1000 {
                return false;
            }
        }
        self.last_emit_ms.store(now, Ordering::SeqCst);
        let emit = lock(&self.emit).clone();
        if let Some(emit) = emit {
            let project_id = lock(&self.project_id).clone();
            emit(
                CHANGED,
                json!({ "projectId": project_id, "id": self.id, "status": status }),
            );
        }
        true
    }
}

static CONTROLS: OnceLock<Mutex<HashMap<String, Arc<Control>>>> = OnceLock::new();

fn controls() -> &'static Mutex<HashMap<String, Arc<Control>>> {
    CONTROLS.get_or_init(Mutex::default)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

fn control_for(folder: &Path, id: &str) -> Arc<Control> {
    let key = format!("{}\u{1f}{id}", folder.display());
    let mut map = lock(controls());
    if let Some(existing) = map.get(&key) {
        return existing.clone();
    }
    let control = Arc::new(Control {
        key: key.clone(),
        folder: folder.to_path_buf(),
        id: id.to_owned(),
        stop: AtomicBool::new(false),
        deleted: AtomicBool::new(false),
        pid: AtomicU32::new(0),
        monitor: AtomicBool::new(false),
        last_emit_ms: AtomicI64::new(0),
        lock: Mutex::default(),
        emit: Mutex::default(),
        project_id: Mutex::default(),
    });
    map.insert(key, control.clone());
    control
}

/// Handles one post on its own thread, answering with an event of the same name. Nothing here
/// blocks the shell/UI thread.
pub fn handle(action: &'static str, data: Value, projects: &[(String, String)], emit: Emit) {
    let request_id = data.get("requestId").cloned().unwrap_or(Value::Null);
    let projects = projects.to_vec();
    let fallback = emit.clone();
    let moved_emit = emit;
    let spawned = std::thread::Builder::new()
        .name("ada-errand".into())
        .spawn(move || {
            dispatch(action, &data, &projects, &moved_emit);
        });
    if let Err(error) = spawned {
        fallback(
            action,
            json!({
                "requestId": request_id,
                "ok": false,
                "error": format!("cannot start errand worker: {error}"),
            }),
        );
    }
}

fn dispatch(action: &'static str, data: &Value, projects: &[(String, String)], emit: &Emit) {
    let request_id = data.get("requestId").cloned().unwrap_or(Value::Null);
    let project_id = data
        .get("projectId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let result = match action {
        LIST => resolve_folder(projects, &project_id)
            .and_then(|folder| list(&folder, &project_id, emit)),
        SAVE => resolve_folder(projects, &project_id)
            .and_then(|folder| save(&folder, &project_id, data, emit)),
        START => {
            let id = required_id(data);
            match (resolve_folder(projects, &project_id), id) {
                (Ok(folder), Ok(id)) => start(&folder, &project_id, &id, emit)
                    .map(|view| json!({ "errand": view })),
                (Err(error), _) | (_, Err(error)) => Err(error),
            }
        }
        STOP => {
            let id = required_id(data);
            match (resolve_folder(projects, &project_id), id) {
                (Ok(folder), Ok(id)) => stop(&folder, &project_id, &id, emit)
                    .map(|view| json!({ "errand": view })),
                (Err(error), _) | (_, Err(error)) => Err(error),
            }
        }
        RESTART => {
            let id = required_id(data);
            match (resolve_folder(projects, &project_id), id) {
                (Ok(folder), Ok(id)) => restart(&folder, &project_id, &id, emit)
                    .map(|view| json!({ "errand": view })),
                (Err(error), _) | (_, Err(error)) => Err(error),
            }
        }
        DELETE => {
            let id = required_id(data);
            match (resolve_folder(projects, &project_id), id) {
                (Ok(folder), Ok(id)) => delete(&folder, &project_id, &id, emit),
                (Err(error), _) | (_, Err(error)) => Err(error),
            }
        }
        LOG => {
            let id = required_id(data);
            match (resolve_folder(projects, &project_id), id) {
                (Ok(folder), Ok(id)) => log(&folder, &project_id, &id, data, emit),
                (Err(error), _) | (_, Err(error)) => Err(error),
            }
        }
        _ => Err(format!("unknown errand command {action}")),
    };
    let reply = match result {
        Ok(value) => {
            let mut object = value.as_object().cloned().unwrap_or_default();
            object.insert("requestId".into(), request_id);
            object.insert("ok".into(), Value::Bool(true));
            Value::Object(object)
        }
        Err(error) => json!({ "requestId": request_id, "ok": false, "error": error }),
    };
    emit(action, reply);
}

fn required_id(data: &Value) -> Result<String, String> {
    let id = data
        .get("id")
        .and_then(Value::as_str)
        .ok_or("id is required")?
        .to_owned();
    validate_id(&id)?;
    Ok(id)
}

fn resolve_folder(projects: &[(String, String)], project_id: &str) -> Result<PathBuf, String> {
    if project_id.trim().is_empty() {
        return Err("projectId is required".into());
    }
    let folder = projects
        .iter()
        .find(|(id, _)| id == project_id)
        .map(|(_, folder)| folder.trim())
        .ok_or("unknown project")?;
    if folder.is_empty() {
        return Err("this project has no folder recorded".into());
    }
    let path = PathBuf::from(folder);
    if !path.is_dir() {
        return Err("the project folder does not exist".into());
    }
    Ok(path)
}

fn validate_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > 32 {
        return Err("errand id must be 1-32 characters".into());
    }
    if id.contains("..") {
        return Err("errand id cannot contain ..".into());
    }
    let bytes = id.as_bytes();
    let first = bytes[0];
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return Err("errand id must start with a lowercase letter or digit".into());
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
    {
        return Err("errand id may only use lowercase letters, digits and -".into());
    }
    Ok(())
}

fn encargos_root(folder: &Path) -> PathBuf {
    folder.join(".ada").join("encargos")
}

fn errand_dir(folder: &Path, id: &str) -> Result<PathBuf, String> {
    validate_id(id)?;
    Ok(encargos_root(folder).join(id))
}

fn log_path(folder: &Path, id: &str) -> Result<PathBuf, String> {
    Ok(errand_dir(folder, id)?.join("output.log"))
}

fn load_file(dir: &Path) -> Result<ErrandFile, String> {
    let path = dir.join("errand.json");
    let text = fs::read_to_string(&path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            "errand not found".to_owned()
        } else {
            format!("cannot read errand.json: {error}")
        }
    })?;
    serde_json::from_str(&text).map_err(|error| format!("invalid errand.json: {error}"))
}

fn write_file(dir: &Path, file: &ErrandFile) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|error| format!("cannot create errand folder: {error}"))?;
    let text = serde_json::to_string_pretty(file)
        .map_err(|error| format!("cannot encode errand.json: {error}"))?;
    fs::write(dir.join("errand.json"), text)
        .map_err(|error| format!("cannot write errand.json: {error}"))
}

fn view_of(file: &ErrandFile, running: bool, folder: &Path, id: &str) -> Result<ErrandView, String> {
    let status = if running {
        "running"
    } else if file.last_exit.is_some_and(|code| code != 0) {
        "failed"
    } else {
        "stopped"
    };
    Ok(ErrandView {
        errand: file.clone(),
        status,
        log_path: log_path(folder, id)?.to_string_lossy().into_owned(),
    })
}

fn generate_id(folder: &Path) -> Result<String, String> {
    let root = encargos_root(folder);
    for _ in 0..32 {
        let simple = uuid::Uuid::new_v4().simple().to_string();
        let id = format!("er-{}", &simple[..8]);
        if !root.join(&id).exists() {
            return Ok(id);
        }
    }
    Err("cannot allocate a free errand id".into())
}

struct SaveInput {
    id: Option<String>,
    title: String,
    command: String,
    restart: RestartPolicy,
    every_seconds: Option<u64>,
}

fn parse_restart(value: Option<&Value>) -> Result<RestartPolicy, String> {
    match value {
        None | Some(Value::Null) => Ok(RestartPolicy::Never),
        Some(Value::String(text)) => match text.as_str() {
            "never" => Ok(RestartPolicy::Never),
            "on-failure" => Ok(RestartPolicy::OnFailure),
            "always" => Ok(RestartPolicy::Always),
            other => Err(format!(
                "restart must be never, on-failure or always (got {other})"
            )),
        },
        Some(_) => Err("restart must be never, on-failure or always".into()),
    }
}

fn parse_every(value: Option<&Value>) -> Result<Option<u64>, String> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => {
            let number = number
                .as_i64()
                .or_else(|| {
                    number
                        .as_f64()
                        .filter(|f| f.is_finite() && f.fract() == 0.0)
                        .map(|f| f as i64)
                })
                .ok_or("everySeconds must be a whole number")?;
            if !(1..=86_400).contains(&number) {
                return Err("everySeconds must be between 1 and 86400".into());
            }
            Ok(Some(number as u64))
        }
        Some(_) => Err("everySeconds must be a number".into()),
    }
}

fn parse_save(data: &Value) -> Result<SaveInput, String> {
    let title = data
        .get("title")
        .and_then(Value::as_str)
        .ok_or("title is required")?
        .trim()
        .to_owned();
    let title_len = title.chars().count();
    if title_len == 0 || title_len > 80 {
        return Err("title must be 1-80 characters".into());
    }
    let command = data
        .get("command")
        .and_then(Value::as_str)
        .ok_or("command is required")?
        .to_owned();
    if command.trim().is_empty() || command.len() > 65_536 {
        return Err("command must be 1-65536 bytes".into());
    }
    let id = match data.get("id") {
        None | Some(Value::Null) => None,
        Some(Value::String(raw)) => {
            if raw.is_empty() {
                None
            } else {
                validate_id(raw)?;
                Some(raw.clone())
            }
        }
        Some(_) => return Err("id must be a string".into()),
    };
    let restart = parse_restart(data.get("restart"))?;
    let every_seconds = parse_every(data.get("everySeconds"))?;
    Ok(SaveInput {
        id,
        title,
        command,
        restart,
        every_seconds,
    })
}

fn list(folder: &Path, project_id: &str, emit: &Emit) -> Result<Value, String> {
    let root = encargos_root(folder);
    let mut names = Vec::new();
    if root.is_dir() {
        let entries = fs::read_dir(&root).map_err(|error| format!("cannot list errands: {error}"))?;
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str()
                && validate_id(name).is_ok()
                && entry.path().join("errand.json").is_file()
            {
                names.push(name.to_owned());
            }
        }
    }
    names.sort();
    let mut errands = Vec::new();
    for id in names {
        let ctrl = control_for(folder, &id);
        let file = match reconcile(folder, &id, project_id, emit, &ctrl) {
            Ok(file) => file,
            Err(_) => continue,
        };
        let running = file
            .pid
            .is_some_and(|pid| is_running(&file, pid, &ctrl));
        if let Ok(view) = view_of(&file, running, folder, &id) {
            errands.push(view);
        }
    }
    Ok(json!({ "projectId": project_id, "errands": errands }))
}

fn save(folder: &Path, project_id: &str, data: &Value, emit: &Emit) -> Result<Value, String> {
    let input = parse_save(data)?;
    let id = match input.id {
        Some(id) => id,
        None => generate_id(folder)?,
    };
    validate_id(&id)?;
    let ctrl = control_for(folder, &id);
    ctrl.attach(project_id, emit);
    let dir = errand_dir(folder, &id)?;
    let existing = load_file(&dir).ok();
    let needs_stop = ctrl.monitor.load(Ordering::SeqCst)
        || existing
            .as_ref()
            .is_some_and(|file| file.pid.is_some_and(|pid| process_matches(file, pid)));
    if needs_stop {
        let _ = stop(folder, project_id, &id, emit)?;
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    while ctrl.monitor.load(Ordering::SeqCst) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let now = now_ms();
    let mut file = existing.unwrap_or_else(|| ErrandFile {
        schema: 1,
        id: id.clone(),
        title: String::new(),
        command: String::new(),
        cwd: String::new(),
        restart: RestartPolicy::Never,
        every_seconds: None,
        created_at: now,
        updated_at: now,
        runs: 0,
        pid: None,
        process_start: None,
        started_at: 0,
        last_exit: None,
        last_exit_at: None,
    });
    file.id = id.clone();
    file.title = input.title;
    file.command = input.command;
    file.cwd = folder.to_string_lossy().into_owned();
    file.restart = input.restart;
    file.every_seconds = input.every_seconds;
    file.updated_at = now;
    file.pid = None;
    file.process_start = None;
    file.last_exit = None;
    file.last_exit_at = None;
    {
        let _guard = lock(&ctrl.lock);
        write_file(&dir, &file)?;
    }
    let view = view_of(&file, false, folder, &id)?;
    ctrl.changed("stopped", true);
    Ok(json!({ "errand": view }))
}

fn reconcile(
    folder: &Path,
    id: &str,
    project_id: &str,
    emit: &Emit,
    ctrl: &Arc<Control>,
) -> Result<ErrandFile, String> {
    let dir = errand_dir(folder, id)?;
    let mut file = load_file(&dir)?;
    ctrl.attach(project_id, emit);
    let Some(pid) = file.pid else {
        return Ok(file);
    };
    if ctrl.monitor.load(Ordering::SeqCst) && ctrl.pid.load(Ordering::SeqCst) == pid {
        return Ok(file);
    }
    if process_matches(&file, pid) {
        ctrl.stop.store(false, Ordering::SeqCst);
        ctrl.pid.store(pid, Ordering::SeqCst);
        let _ = try_launch_monitor(ctrl, None, pid);
        return Ok(file);
    }
    let _guard = lock(&ctrl.lock);
    if let Ok(mut fresh) = load_file(&dir)
        && fresh.pid == Some(pid)
    {
        fresh.pid = None;
        fresh.process_start = None;
        fresh.updated_at = now_ms();
        let _ = write_file(&dir, &fresh);
        file = fresh;
    }
    Ok(file)
}

fn start(folder: &Path, project_id: &str, id: &str, emit: &Emit) -> Result<ErrandView, String> {
    validate_id(id)?;
    let ctrl = control_for(folder, id);
    ctrl.attach(project_id, emit);
    let dir = errand_dir(folder, id)?;
    let mut file = reconcile(folder, id, project_id, emit, &ctrl)?;
    if let Some(pid) = file.pid
        && is_running(&file, pid, &ctrl)
        && ctrl.monitor.load(Ordering::SeqCst)
    {
        ctrl.changed("running", true);
        return view_of(&file, true, folder, id);
    }
    // A leftover monitor from a backoff wait or a just-dead process is stopped first.
    if ctrl.monitor.load(Ordering::SeqCst) {
        ctrl.stop.store(true, Ordering::SeqCst);
        let deadline = Instant::now() + Duration::from_secs(2);
        while ctrl.monitor.load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    if ctrl.monitor.load(Ordering::SeqCst) {
        return Err("the errand is still stopping".into());
    }
    ctrl.stop.store(false, Ordering::SeqCst);
    ctrl.deleted.store(false, Ordering::SeqCst);
    let log = dir.join("output.log");
    trim_log_if_needed(&log)?;
    let child;
    let pid;
    {
        let guard = lock(&ctrl.lock);
        file = load_file(&dir)?;
        file.pid = None;
        file.process_start = None;
        let spawned = spawn_child(folder, &file.command, &log)?;
        child = spawned;
        pid = child.id();
        let start_token = crate::platform::process::process_start_token(pid);
        let now = now_ms();
        file.pid = Some(pid);
        file.process_start = start_token;
        file.started_at = now;
        file.runs = file.runs.saturating_add(1);
        file.last_exit = None;
        file.last_exit_at = None;
        file.updated_at = now;
        write_file(&dir, &file)?;
        ctrl.pid.store(pid, Ordering::SeqCst);
        drop(guard);
    }
    if !try_launch_monitor(&ctrl, Some(child), pid)? {
        crate::platform::process::kill_session(pid);
        return Err("errand monitor is already running".into());
    }
    ctrl.changed("running", true);
    view_of(&file, true, folder, id)
}

fn stop(folder: &Path, project_id: &str, id: &str, emit: &Emit) -> Result<ErrandView, String> {
    validate_id(id)?;
    let ctrl = control_for(folder, id);
    ctrl.attach(project_id, emit);
    let dir = errand_dir(folder, id)?;
    let file = reconcile(folder, id, project_id, emit, &ctrl)?;
    let pid = file.pid.unwrap_or(0);
    ctrl.stop.store(true, Ordering::SeqCst);
    if pid != 0 && is_running(&file, pid, &ctrl) {
        crate::platform::process::terminate_session(pid);
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && crate::platform::process::is_pid_alive(pid) {
            std::thread::sleep(Duration::from_millis(50));
        }
        if crate::platform::process::is_pid_alive(pid) {
            crate::platform::process::kill_session(pid);
            let deadline = Instant::now() + Duration::from_secs(1);
            while Instant::now() < deadline && crate::platform::process::is_pid_alive(pid) {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    while ctrl.monitor.load(Ordering::SeqCst) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut latest;
    {
        let _guard = lock(&ctrl.lock);
        latest = load_file(&dir)?;
        if latest.pid.is_some() || latest.process_start.is_some() {
            latest.pid = None;
            latest.process_start = None;
            latest.last_exit = None;
            latest.last_exit_at = Some(now_ms());
            latest.updated_at = now_ms();
            write_file(&dir, &latest)?;
        }
    }
    ctrl.changed("stopped", true);
    view_of(&latest, false, folder, id)
}

fn restart(folder: &Path, project_id: &str, id: &str, emit: &Emit) -> Result<ErrandView, String> {
    validate_id(id)?;
    let _ = stop(folder, project_id, id, emit)?;
    start(folder, project_id, id, emit)
}

fn delete(folder: &Path, project_id: &str, id: &str, emit: &Emit) -> Result<Value, String> {
    validate_id(id)?;
    let dir = errand_dir(folder, id)?;
    if !dir.exists() {
        return Err("errand not found".into());
    }
    let ctrl = control_for(folder, id);
    ctrl.attach(project_id, emit);
    let file = reconcile(folder, id, project_id, emit, &ctrl)?;
    let pid = file.pid.unwrap_or(0);
    ctrl.stop.store(true, Ordering::SeqCst);
    if pid != 0 && is_running(&file, pid, &ctrl) {
        crate::platform::process::terminate_session(pid);
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && crate::platform::process::is_pid_alive(pid) {
            std::thread::sleep(Duration::from_millis(50));
        }
        if crate::platform::process::is_pid_alive(pid) {
            crate::platform::process::kill_session(pid);
            let deadline = Instant::now() + Duration::from_secs(1);
            while Instant::now() < deadline && crate::platform::process::is_pid_alive(pid) {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    while ctrl.monitor.load(Ordering::SeqCst) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    ctrl.deleted.store(true, Ordering::SeqCst);
    ctrl.changed("stopped", true);
    let metadata = fs::symlink_metadata(&dir)
        .map_err(|error| format!("cannot read errand folder: {error}"))?;
    let removed = if metadata.file_type().is_symlink() {
        fs::remove_file(&dir)
    } else {
        fs::remove_dir_all(&dir)
    };
    removed.map_err(|error| format!("cannot delete errand folder: {error}"))?;
    lock(controls()).remove(&ctrl.key);
    Ok(json!({ "id": id }))
}

fn log(
    folder: &Path,
    project_id: &str,
    id: &str,
    data: &Value,
    emit: &Emit,
) -> Result<Value, String> {
    validate_id(id)?;
    let ctrl = control_for(folder, id);
    ctrl.attach(project_id, emit);
    let file = reconcile(folder, id, project_id, emit, &ctrl)?;
    let running = file
        .pid
        .is_some_and(|pid| is_running(&file, pid, &ctrl));
    let path = log_path(folder, id)?;
    let size = file_len(&path);
    let requested = data.get("offset").and_then(Value::as_u64).unwrap_or(0);
    let start = requested.min(size);
    let mut bytes = Vec::new();
    if start < size {
        let mut reader =
            File::open(&path).map_err(|error| format!("cannot read output.log: {error}"))?;
        reader
            .seek(SeekFrom::Start(start))
            .map_err(|error| format!("cannot seek output.log: {error}"))?;
        reader
            .take(LOG_READ_MAX as u64)
            .read_to_end(&mut bytes)
            .map_err(|error| format!("cannot read output.log: {error}"))?;
    }
    let bytes_read = bytes.len() as u64;
    let offset = start + bytes_read;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let truncated = offset < size || size > MAX_LOG_BYTES;
    Ok(json!({
        "text": text,
        "offset": offset,
        "size": size,
        "truncated": truncated,
        "running": running,
    }))
}

fn file_len(path: &Path) -> u64 {
    fs::metadata(path).map(|meta| meta.len()).unwrap_or(0)
}

fn trim_log_if_needed(path: &Path) -> Result<(), String> {
    let size = file_len(path);
    if size <= MAX_LOG_BYTES {
        return Ok(());
    }
    let mut file = File::open(path).map_err(|error| format!("cannot open output.log: {error}"))?;
    let start = size - TRIM_KEEP;
    file.seek(SeekFrom::Start(start))
        .map_err(|error| format!("cannot seek output.log: {error}"))?;
    let mut tail = Vec::new();
    file.take(TRIM_KEEP)
        .read_to_end(&mut tail)
        .map_err(|error| format!("cannot read output.log: {error}"))?;
    let mut out = OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(path)
        .map_err(|error| format!("cannot trim output.log: {error}"))?;
    out.write_all(&tail)
        .map_err(|error| format!("cannot write output.log: {error}"))?;
    Ok(())
}

fn spawn_child(folder: &Path, command: &str, log: &Path) -> Result<Child, String> {
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .map_err(|error| format!("cannot open output.log: {error}"))?;
    let mut cmd = child_command(folder, command)?;
    cmd.current_dir(folder)
        .stdin(Stdio::null())
        .stdout(Stdio::from(
            file.try_clone()
                .map_err(|error| format!("cannot share output.log: {error}"))?,
        ))
        .stderr(Stdio::from(file));
    cmd.spawn()
        .map_err(|error| format!("cannot start command: {error}"))
}

fn child_command(folder: &Path, command: &str) -> Result<std::process::Command, String> {
    let env = crate::runtime_env::current();
    let invocation = env.default_invocation().ok_or_else(|| {
        "no shell was detected in the runtime environment; command refused".to_owned()
    })?;
    let mut args: Vec<OsString> = invocation
        .args_prefix
        .iter()
        .map(OsString::from)
        .collect();
    args.push(OsString::from(command));
    crate::platform::process::new_session_command(&invocation.program, &args, folder)
}

/// Whether `line` (from the OS) is the shell line that runs `command`.
pub(crate) fn command_matches(command: &str, line: &str) -> bool {
    let command = command.trim();
    let line = line.trim();
    if command.is_empty() || line.is_empty() {
        return false;
    }
    if line == command {
        return true;
    }
    const PREFIXES: [&str; 17] = [
        "sh -c ",
        "/bin/sh -c ",
        "/usr/bin/sh -c ",
        "bash -c ",
        "/bin/bash -c ",
        "/usr/bin/bash -c ",
        "zsh -c ",
        "/bin/zsh -c ",
        "cmd /C ",
        "cmd /c ",
        "cmd.exe /C ",
        "cmd.exe /c ",
        "/usr/bin/env sh -c ",
        "/usr/bin/env bash -c ",
        "setsid sh -c ",
        "/usr/bin/setsid sh -c ",
        "/bin/setsid sh -c ",
    ];
    for prefix in PREFIXES {
        if let Some(rest) = line.strip_prefix(prefix)
            && rest.trim() == command
        {
            return true;
        }
    }
    false
}

fn process_matches(file: &ErrandFile, pid: u32) -> bool {
    if !crate::platform::process::is_pid_alive(pid) {
        return false;
    }
    if let (Some(saved), Some(current)) = (
        &file.process_start,
        crate::platform::process::process_start_token(pid),
    ) && saved != &current
    {
        return false;
    }
    match crate::platform::process::process_command_line(pid) {
        Some(line) => command_matches(&file.command, &line),
        None => false,
    }
}

/// Whether `pid` is the process this control started or adopted. A shell may `exec` its last
/// command (so `/proc/<pid>/cmdline` no longer shows the wrapper line), so once a monitor owns the
/// pid its liveness is the monitor's pid, not a fresh command-line comparison. Unmonitored pids
/// still need the full command-line match.
fn is_running(file: &ErrandFile, pid: u32, ctrl: &Control) -> bool {
    if !crate::platform::process::is_pid_alive(pid) {
        return false;
    }
    (ctrl.monitor.load(Ordering::SeqCst) && ctrl.pid.load(Ordering::SeqCst) == pid)
        || process_matches(file, pid)
}

fn try_launch_monitor(ctrl: &Arc<Control>, child: Option<Child>, pid: u32) -> Result<bool, String> {
    if ctrl.monitor.swap(true, Ordering::SeqCst) {
        if let Some(child) = child {
            let pid = child.id();
            crate::platform::process::kill_session(pid);
            drop(child);
        }
        return Ok(false);
    }
    let control = ctrl.clone();
    let folder = ctrl.folder.clone();
    let id = ctrl.id.clone();
    let spawned = std::thread::Builder::new()
        .name(format!("ada-errand-{id}"))
        .spawn(move || monitor(control, folder, id, child, pid));
    match spawned {
        Ok(_) => Ok(true),
        Err(error) => {
            ctrl.monitor.store(false, Ordering::SeqCst);
            Err(format!("cannot start errand monitor: {error}"))
        }
    }
}

fn watch_log(ctrl: &Control, log: &Path, seen: &mut u64) {
    let len = file_len(log);
    if len != *seen && ctrl.changed("running", false) {
        *seen = len;
    }
}

fn monitor(ctrl: Arc<Control>, folder: PathBuf, id: String, mut child: Option<Child>, mut pid: u32) {
    let dir = folder.join(".ada").join("encargos").join(&id);
    let log = dir.join("output.log");
    let mut seen = file_len(&log);
    let mut failures: u32 = 0;
    loop {
        let exit_code: Option<i32> = if let Some(running) = child.as_mut() {
            loop {
                match running.try_wait() {
                    Ok(Some(status)) => break status.code(),
                    Ok(None) => {}
                    Err(_) => break None,
                }
                watch_log(&ctrl, &log, &mut seen);
                std::thread::sleep(Duration::from_millis(30));
            }
        } else {
            loop {
                if !crate::platform::process::is_pid_alive(pid) {
                    break None;
                }
                watch_log(&ctrl, &log, &mut seen);
                std::thread::sleep(Duration::from_millis(100));
            }
        };
        let stopped = ctrl.stop.load(Ordering::SeqCst) || ctrl.deleted.load(Ordering::SeqCst);
        let now = now_ms();
        {
            let _guard = lock(&ctrl.lock);
            if !ctrl.deleted.load(Ordering::SeqCst)
                && let Ok(mut file) = load_file(&dir)
                && (file.pid == Some(pid) || file.pid.is_none())
            {
                file.pid = None;
                file.process_start = None;
                file.updated_at = now;
                if stopped {
                    file.last_exit = None;
                    file.last_exit_at = Some(now);
                } else {
                    file.last_exit = exit_code;
                    file.last_exit_at = Some(now);
                }
                let _ = write_file(&dir, &file);
            }
        }
        let status = if stopped {
            "stopped"
        } else if exit_code.is_some_and(|code| code != 0) {
            "failed"
        } else {
            "stopped"
        };
        ctrl.changed(status, true);
        if stopped {
            break;
        }
        let file = match load_file(&dir) {
            Ok(file) => file,
            Err(_) => break,
        };
        let failed = !matches!(exit_code, Some(0));
        let should_restart = match file.restart {
            RestartPolicy::Never => false,
            RestartPolicy::OnFailure => failed,
            RestartPolicy::Always => true,
        };
        if !should_restart {
            break;
        }
        if failed {
            failures = failures.saturating_add(1);
        } else {
            failures = 0;
        }
        let base = file.every_seconds.unwrap_or(1).max(2);
        let delay = if failed {
            base.max(1u64 << failures.min(5)).min(60)
        } else {
            base
        };
        let deadline = Instant::now() + Duration::from_secs(delay);
        let mut interrupted = false;
        while Instant::now() < deadline {
            if ctrl.stop.load(Ordering::SeqCst) || ctrl.deleted.load(Ordering::SeqCst) {
                interrupted = true;
                break;
            }
            watch_log(&ctrl, &log, &mut seen);
            std::thread::sleep(Duration::from_millis(50));
        }
        if interrupted {
            let now = now_ms();
            {
                let _guard = lock(&ctrl.lock);
                if !ctrl.deleted.load(Ordering::SeqCst)
                    && let Ok(mut file) = load_file(&dir)
                {
                    file.pid = None;
                    file.process_start = None;
                    file.last_exit = None;
                    file.last_exit_at = Some(now);
                    file.updated_at = now;
                    let _ = write_file(&dir, &file);
                }
            }
            ctrl.changed("stopped", true);
            break;
        }
        let _ = trim_log_if_needed(&log);
        match spawn_child(&folder, &file.command, &log) {
            Ok(spawned) => {
                pid = spawned.id();
                let start_token = crate::platform::process::process_start_token(pid);
                let now = now_ms();
                {
                    let _guard = lock(&ctrl.lock);
                    if let Ok(mut current) = load_file(&dir) {
                        current.pid = Some(pid);
                        current.process_start = start_token;
                        current.started_at = now;
                        current.runs = current.runs.saturating_add(1);
                        current.last_exit = None;
                        current.last_exit_at = None;
                        current.updated_at = now;
                        let _ = write_file(&dir, &current);
                    }
                }
                ctrl.pid.store(pid, Ordering::SeqCst);
                child = Some(spawned);
                seen = file_len(&log);
                ctrl.changed("running", true);
            }
            Err(_) => {
                let now = now_ms();
                {
                    let _guard = lock(&ctrl.lock);
                    if !ctrl.deleted.load(Ordering::SeqCst)
                        && let Ok(mut file) = load_file(&dir)
                    {
                        file.pid = None;
                        file.process_start = None;
                        file.last_exit = Some(127);
                        file.last_exit_at = Some(now);
                        file.updated_at = now;
                        let _ = write_file(&dir, &file);
                    }
                }
                ctrl.changed("failed", true);
                break;
            }
        }
    }
    ctrl.pid.store(0, Ordering::SeqCst);
    ctrl.monitor.store(false, Ordering::SeqCst);
}

