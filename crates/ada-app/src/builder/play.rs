//! Play: opening what the Builder made. The output lives in `<project>/.ada/builder`; when a
//! launchable file is there (`index.html` in the workspace or common output folders, or an
//! executable output) it is opened with the OS opener ([`crate::platform::desktop::open_path`]).
//! When the workspace has no runnable output the answer is the honest `no output`; nothing else
//! is invoked.
//!
//! Command, view to app (a post): `builder.play` `{ projectId }`. The post runs on a thread of its
//! own, so the UI thread never waits for the filesystem or the opener. A second Play of a project
//! whose first one has not answered is refused.
//!
//! Event, app to view: `builder.play`, one object per post, always:
//!
//! ```json
//! { "projectId": "p1", "ok": true, "path": "/.../.ada/builder/index.html" }
//! { "projectId": "p1", "ok": false, "error": "no output" }
//! ```
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ada_domain::Project;
use serde_json::{Value, json};

pub const COMMAND: &str = "builder.play";
pub const REPLY: &str = "builder.play";
pub const COMMANDS: [&str; 1] = [COMMAND];

/// How a test (or a host seam) opens a path; production uses the OS opener.
pub type Opener = Arc<dyn Fn(&Path) -> Result<(), String> + Send + Sync>;

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Miller columns of conventional web output, checked in order.
const WEB_OUTPUTS: [&str; 6] = [
    "index.html",
    "dist/index.html",
    "build/index.html",
    "out/index.html",
    "public/index.html",
    "site/index.html",
];

/// Looks in the workspace for a launchable output: a conventional `index.html`, else an
/// executable built file at the workspace root or in a common output folder.
pub fn find_output(workspace: &Path) -> Option<PathBuf> {
    if !workspace.is_dir() {
        return None;
    }
    for relative in WEB_OUTPUTS {
        let path = workspace.join(relative);
        if path.is_file() {
            return Some(path);
        }
    }
    let dirs = [
        workspace.to_path_buf(),
        workspace.join("dist"),
        workspace.join("build"),
        workspace.join("out"),
    ];
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                let hidden = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with('.'));
                !hidden
                    && path.is_file()
                    && crate::platform::fs::is_executable(path)
            })
            .collect();
        files.sort();
        if let Some(path) = files.into_iter().next() {
            return Some(path);
        }
    }
    None
}

/// One answer to a `builder.play` post.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub project_id: String,
    pub outcome: Result<PathBuf, String>,
}

impl Reply {
    fn failed(project_id: &str, error: impl Into<String>) -> Self {
        Self {
            project_id: project_id.to_owned(),
            outcome: Err(error.into()),
        }
    }

    /// The object the views read (see the module docs).
    pub fn to_json(&self) -> Value {
        match &self.outcome {
            Ok(path) => json!({
                "projectId": self.project_id,
                "ok": true,
                "path": path.display().to_string(),
            }),
            Err(error) => json!({
                "projectId": self.project_id,
                "ok": false,
                "error": error,
            }),
        }
    }
}

/// Delivers an answer to the shell. Called from the Play thread (and, for a refused post, from the
/// caller's own): it must not block.
pub type Deliver = Arc<dyn Fn(Reply) + Send + Sync>;

/// Everything a post needs from the shell.
pub struct Env<'a> {
    pub projects: &'a [Project],
    pub deliver: Deliver,
    /// Test seam; `None` uses the OS opener.
    pub opener: Option<Opener>,
}

/// The Plays in flight, one per project. Cheap to clone.
#[derive(Clone, Default)]
pub struct Plays {
    active: Arc<Mutex<HashSet<String>>>,
}

/// A project's Play being in flight; dropping it (also on a panic) frees the project.
struct Flight {
    active: Arc<Mutex<HashSet<String>>>,
    project_id: String,
}

impl Drop for Flight {
    fn drop(&mut self) {
        locked(&self.active).remove(&self.project_id);
    }
}

struct Job {
    project_id: String,
    workspace: PathBuf,
    opener: Option<Opener>,
    deliver: Deliver,
    _flight: Flight,
}

impl Plays {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_running(&self, project_id: &str) -> bool {
        locked(&self.active).contains(project_id)
    }

    /// `builder.play`. Every outcome, a refusal included, is delivered through `env.deliver`: a
    /// refusal at once (nothing is launched), the rest from the Play's own thread.
    pub fn post(&self, env: &Env<'_>, data: &Value) {
        let project_id = data["projectId"].as_str().unwrap_or("").to_owned();
        match self.begin(env, &project_id) {
            Ok(job) => {
                let deliver = env.deliver.clone();
                let spawned = std::thread::Builder::new()
                    .name("builder-play".into())
                    .spawn(move || {
                        let reply = play(&job);
                        (job.deliver)(reply);
                    });
                if let Err(error) = spawned {
                    deliver(Reply::failed(
                        &project_id,
                        format!("cannot start the play thread: {error}"),
                    ));
                }
            }
            Err(reply) => (env.deliver)(*reply),
        }
    }

    /// Checks the post and claims the project; the `Err` is the answer to give instead.
    fn begin(&self, env: &Env<'_>, project_id: &str) -> Result<Job, Box<Reply>> {
        let refuse = |error: &str| Box::new(Reply::failed(project_id, error));
        if project_id.is_empty() {
            return Err(refuse("projectId is required"));
        }
        let project = env
            .projects
            .iter()
            .find(|p| p.id.as_str() == project_id)
            .ok_or_else(|| refuse("unknown project"))?;
        let folder = project.folder.trim();
        if folder.is_empty() {
            return Err(refuse("this project has no folder recorded"));
        }
        if !locked(&self.active).insert(project_id.to_owned()) {
            return Err(refuse("a play is already running for this project"));
        }
        Ok(Job {
            project_id: project_id.to_owned(),
            workspace: super::workspace(Path::new(folder)),
            opener: env.opener.clone(),
            deliver: env.deliver.clone(),
            _flight: Flight {
                active: self.active.clone(),
                project_id: project_id.to_owned(),
            },
        })
    }
}

/// The whole Play, on its own thread.
fn play(job: &Job) -> Reply {
    let Some(output) = find_output(&job.workspace) else {
        return Reply::failed(&job.project_id, "no output");
    };
    let opened = match &job.opener {
        Some(opener) => opener(&output),
        None => crate::platform::desktop::open_path(&output)
            .map_err(|error| format!("cannot open {}: {error}", output.display())),
    };
    match opened {
        Ok(()) => Reply {
            project_id: job.project_id.clone(),
            outcome: Ok(output),
        },
        Err(error) => Reply::failed(&job.project_id, error),
    }
}

