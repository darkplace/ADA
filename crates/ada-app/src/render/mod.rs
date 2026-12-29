//! Project renders run on a worker thread and report through the same NSH event queue as media jobs.
mod process;

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ada_domain::Project;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

pub const START: &str = "render.start";
pub const CANCEL: &str = "render.cancel";
pub const PICK: &str = "render.pick";
pub const COMMANDS: [&str; 3] = [START, CANCEL, PICK];

const FIRST_FRAME: &str = "frame-0001.png";
const VIDEO: &str = "render.webm";
pub(crate) const PIPELINE_SCENE: &str = "scene.html";
pub(crate) const PIPELINE_POSTER: &str = "assets/poster.png";
pub(crate) const PIPELINE_TEASER: &str = "assets/teaser.webm";

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Format {
    Png,
    Webm,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    project_id: String,
    html: PathBuf,
    fps: u32,
    frames: u32,
    format: Format,
    job_id: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Running,
    Cancelled,
    Publishing,
}

#[derive(Default)]
struct State(Mutex<Phase>);

impl State {
    fn transition(&self, next: Phase) -> bool {
        let mut phase = self.0.lock().unwrap_or_else(|err| err.into_inner());
        if *phase != Phase::Running {
            return false;
        }
        *phase = next;
        true
    }

    fn cancelled(&self) -> bool {
        *self.0.lock().unwrap_or_else(|err| err.into_inner()) == Phase::Cancelled
    }

    fn check(&self) -> Result<(), String> {
        if self.cancelled() {
            return Err("render cancelled".into());
        }
        Ok(())
    }
}

struct Job {
    id: String,
    state: State,
}

type Jobs = Arc<Mutex<HashMap<String, Arc<Job>>>>;

#[derive(Default)]
pub struct Renderer {
    jobs: Jobs,
}

impl Renderer {
    pub fn handle(
        &self,
        projects: &[Project],
        action: &str,
        data: Value,
        emit: &crate::media::Emit,
    ) {
        match action {
            PICK => {
                let emit = Arc::clone(emit);
                let project_id = data["projectId"].clone();
                crate::fs_pick::handle(
                    crate::fs_pick::PICK_FILE,
                    json!({"title": data["title"], "filters": ["html", "htm"]}),
                    Arc::new(move |_, mut reply| {
                        reply["projectId"] = project_id.clone();
                        emit("render.picked", reply);
                    }),
                );
            }
            CANCEL => self.cancel(&data),
            START => {
                let reply = |message| {
                    emit(
                        "render.error",
                        json!({
                            "projectId": data["projectId"], "jobId": data["jobId"], "message": message,
                        }),
                    );
                };
                let request: Request = match serde_json::from_value(data.clone()) {
                    Ok(request) => request,
                    Err(error) => return reply(error.to_string()),
                };
                let Some(project) = projects
                    .iter()
                    .find(|p| p.id.as_str() == request.project_id)
                else {
                    return reply("unknown project".into());
                };
                if project.folder.trim().is_empty() || request.fps == 0 || request.frames == 0 {
                    return reply(
                        "a project folder and positive fps and frames are required".into(),
                    );
                }
                if let Err(error) =
                    self.start(request, PathBuf::from(&project.folder), Arc::clone(emit))
                {
                    reply(error);
                }
            }
            _ => {}
        }
    }

    fn start(
        &self,
        request: Request,
        folder: PathBuf,
        emit: crate::media::Emit,
    ) -> Result<(), String> {
        let project_id = request.project_id.clone();
        let job = Arc::new(Job {
            id: request
                .job_id
                .clone()
                .unwrap_or_else(|| Uuid::new_v4().to_string()),
            state: State::default(),
        });
        {
            let mut jobs = self.jobs.lock().unwrap_or_else(|err| err.into_inner());
            if jobs.contains_key(&project_id) {
                return Err("this project already has a render running".into());
            }
            jobs.insert(project_id.clone(), Arc::clone(&job));
        }

        let jobs = Arc::clone(&self.jobs);
        let result = std::thread::Builder::new()
            .name("ada-render".into())
            .spawn(move || {
                let notify = |name, mut data: Value| {
                    data["jobId"] = json!(job.id);
                    data["projectId"] = json!(request.project_id);
                    emit(name, data);
                };
                let result = run(&request, &folder, &job.state, |frame, preview| {
                    notify(
                        "render.progress",
                        json!({
                            "frame": frame, "total": request.frames, "preview": preview,
                        }),
                    );
                });
                let cancelled = {
                    let mut jobs = jobs.lock().unwrap_or_else(|err| err.into_inner());
                    jobs.remove(&request.project_id);
                    job.state.cancelled()
                };
                if cancelled {
                    notify("render.cancelled", json!({}));
                } else {
                    match result {
                        Ok((path, preview)) => {
                            notify("render.done", json!({ "path": path, "preview": preview }))
                        }
                        Err(message) => {
                            log::warn!("Render job {} failed: {message}", job.id);
                            notify("render.error", json!({ "message": message }));
                        }
                    }
                }
            });
        if let Err(error) = result {
            self.jobs
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .remove(&project_id);
            return Err(format!("cannot start the render worker: {error}"));
        }
        Ok(())
    }

    fn cancel(&self, data: &Value) {
        let project_id = data["projectId"].as_str();
        let job_id = data["jobId"].as_str();
        let jobs = self.jobs.lock().unwrap_or_else(|err| err.into_inner());
        let mut matches = jobs.iter().filter(|(project, job)| {
            project_id.is_none_or(|id| *project == id) && job_id.is_none_or(|id| job.id == id)
        });
        if let Some((_, job)) = matches.next()
            && matches.next().is_none()
        {
            job.state.transition(Phase::Cancelled);
        }
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        for job in self
            .jobs
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .values()
        {
            job.state.transition(Phase::Cancelled);
        }
    }
}

pub(crate) fn html_in_project(root: &Path, input: &Path) -> Result<PathBuf, String> {
    let html = root
        .join(input)
        .canonicalize()
        .map_err(|err| format!("cannot open HTML file {}: {err}", input.display()))?;
    let is_html = html
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm"));
    if !html.starts_with(root) || !is_html || !html.is_file() {
        return Err("choose an HTML file inside the project folder".into());
    }
    Ok(html)
}

fn ensure_directory(path: &Path) -> Result<(), String> {
    match fs::create_dir(path) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
        Err(err) => return Err(format!("cannot create {}: {err}", path.display())),
    }
    if !fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir()) {
        return Err(format!(
            "{} must be a directory inside the project",
            path.display()
        ));
    }
    Ok(())
}

fn output_directory(root: &Path) -> Result<PathBuf, String> {
    let assets = root.join("assets");
    ensure_directory(&assets)?;
    let renders = assets.join("renders");
    ensure_directory(&renders)?;
    Ok(renders)
}

fn run(
    request: &Request,
    folder: &Path,
    state: &State,
    progress: impl FnMut(u32, Option<&Path>),
) -> Result<(PathBuf, PathBuf), String> {
    state.check()?;
    let root = folder
        .canonicalize()
        .map_err(|err| format!("cannot open project folder: {err}"))?;
    if root.to_str().is_none() {
        return Err("the project folder must have a UTF-8 path".into());
    }
    let html = html_in_project(&root, &request.html)?;
    let renders = output_directory(&root)?;
    let staging = tempfile::Builder::new()
        .prefix(".render-")
        .tempdir_in(&renders)
        .map_err(|err| format!("cannot stage render: {err}"))?;
    render_frames(request, &html, staging.path(), state, progress)?;
    let destination = renders.join(Uuid::new_v4().to_string());
    output_directory(&root)?;
    if !state.transition(Phase::Publishing) {
        return Err("render cancelled before publication".into());
    }
    fs::rename(staging.path(), &destination)
        .map_err(|err| format!("cannot publish render in {}: {err}", destination.display()))?;
    let preview = destination.join(FIRST_FRAME);
    let path = match request.format {
        Format::Png => destination,
        Format::Webm => destination.join(VIDEO),
    };
    Ok((path, preview))
}

fn render_frames(
    request: &Request,
    html: &Path,
    staging: &Path,
    state: &State,
    mut progress: impl FnMut(u32, Option<&Path>),
) -> Result<(), String> {
    let first = staging.join(FIRST_FRAME);
    let mut captured: u32 = 0;
    process::capture(request, html, staging, state, |line| {
        let Some((frame, total)) = parse_progress(line) else {
            return;
        };
        if captured.checked_add(1) == Some(frame) && total == request.frames {
            captured = frame;
            progress(frame, (frame == 1).then_some(first.as_path()));
        }
    })?;
    if captured != request.frames || !first.is_file() {
        return Err("ada-render did not produce the complete PNG sequence".into());
    }
    if request.format == Format::Webm {
        process::encode(request, staging, state)?;
    }
    Ok(())
}

/// Invoked by the pipeline's gate worker, using the same capture and encoder as render.start.
pub(crate) fn pipeline_assets(folder: &Path) -> Result<(), String> {
    pipeline_assets_with(folder, |request, html, staging| {
        render_frames(request, html, staging, &State::default(), |_, _| {})
    })
}

fn pipeline_assets_with(
    folder: &Path,
    render: impl FnOnce(&Request, &Path, &Path) -> Result<(), String>,
) -> Result<(), String> {
    let root = folder
        .canonicalize()
        .map_err(|err| format!("cannot open project folder: {err}"))?;
    let request = Request {
        project_id: String::new(),
        html: PIPELINE_SCENE.into(),
        fps: 30,
        frames: 90,
        format: Format::Webm,
        job_id: None,
    };
    let html = html_in_project(&root, &request.html)?;
    let assets = root.join("assets");
    ensure_directory(&assets)?;
    let staging = tempfile::Builder::new()
        .prefix(".render-")
        .tempdir_in(&assets)
        .map_err(|err| format!("cannot stage render: {err}"))?;
    render(&request, &html, staging.path())?;

    ensure_directory(&assets)?;
    let files = [(FIRST_FRAME, PIPELINE_POSTER), (VIDEO, PIPELINE_TEASER)];
    for (source, output) in files {
        if !staging.path().join(source).is_file() {
            return Err(format!("missing output: {output}"));
        }
        if root.join(output).is_dir() {
            return Err(format!("cannot publish render to directory {output}"));
        }
    }
    for (source, output) in files {
        fs::rename(staging.path().join(source), root.join(output))
            .map_err(|err| format!("cannot publish render to {output}: {err}"))?;
    }
    Ok(())
}

fn parse_progress(line: &str) -> Option<(u32, u32)> {
    let (frame, total) = line.strip_prefix("frame ")?.split_once('/')?;
    Some((frame.parse().ok()?, total.parse().ok()?))
}

