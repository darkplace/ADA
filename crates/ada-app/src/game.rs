use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

use ada_domain::Project;
use futures_channel::mpsc::UnboundedSender;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::nsh::Event;

const PLAY: &str = "game.play";
const EXPORT: &str = "game.export";
const PICK_EXPORT: &str = "game.pickExport";
const EXPORT_FOLDER: &str = "game.exportFolder";
pub const COMMANDS: [&str; 3] = [PLAY, EXPORT, PICK_EXPORT];

#[derive(Deserialize)]
struct Request {
    level: PathBuf,
    dir: Option<PathBuf>,
}

#[derive(Default, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
enum Status {
    #[default]
    Idle,
    Choosing,
    Playing,
    Exporting,
    Exported {
        dir: PathBuf,
    },
    Error {
        error: String,
    },
}

impl Status {
    fn busy(&self) -> bool {
        matches!(self, Self::Choosing | Self::Playing | Self::Exporting)
    }
}

#[derive(Default)]
pub struct Host {
    states: HashMap<String, Status>,
}

impl Host {
    pub fn snapshot(&self) -> Value {
        json!(self.states)
    }

    pub fn handle(
        &mut self,
        projects: &[Project],
        action: &'static str,
        mut data: Value,
        events: UnboundedSender<Event>,
    ) -> bool {
        let Some(project) = data["projectId"]
            .as_str()
            .and_then(|id| projects.iter().find(|project| project.id.as_str() == id))
        else {
            return false;
        };
        let project_id = project.id.as_str();
        let status = self.states.entry(project_id.to_owned()).or_default();
        let action = if action == EXPORT_FOLDER {
            if !matches!(status, Status::Choosing) {
                return false;
            }
            let reply = &data["reply"];
            if reply["cancelled"] == true {
                *status = Status::Idle;
                return true;
            }
            let Some(dir) = reply["paths"][0].as_str() else {
                let error = reply["error"].as_str().unwrap_or("No folder selected");
                *status = Status::Error {
                    error: error.into(),
                };
                return true;
            };
            data["dir"] = json!(dir);
            EXPORT
        } else {
            if status.busy() {
                return false;
            }
            action
        };

        let title = data["title"].clone();
        let request = serde_json::from_value(data)
            .map_err(|error| error.to_string())
            .and_then(|request: Request| {
                if project.folder.trim().is_empty() {
                    return Err("No project folder".into());
                }
                if request.level.as_os_str().is_empty() {
                    return Err("No level file selected".into());
                }
                if action == EXPORT && !request.dir.as_ref().is_some_and(|dir| dir.is_absolute()) {
                    return Err("Choose an absolute export folder".into());
                }
                Ok(request)
            });
        let request = match request {
            Ok(request) => request,
            Err(error) => {
                *status = Status::Error { error };
                return true;
            }
        };

        if action == PICK_EXPORT {
            *status = Status::Choosing;
            let project_id = project_id.to_owned();
            crate::fs_pick::handle(
                crate::fs_pick::PICK_FILE,
                json!({ "directory": true, "title": title }),
                Arc::new(move |_, reply| {
                    let _ = events.unbounded_send(Event::Game {
                        action: EXPORT_FOLDER,
                        data: json!({
                            "projectId": project_id,
                            "level": request.level,
                            "reply": reply,
                        }),
                    });
                }),
            );
        } else {
            let dir = if action == EXPORT { request.dir } else { None };
            *status = if dir.is_some() {
                Status::Exporting
            } else {
                Status::Playing
            };
            let project_id = project_id.to_owned();
            let folder = PathBuf::from(&project.folder);
            if let Err(error) =
                std::thread::Builder::new()
                    .name("ada-game".into())
                    .spawn(move || {
                        let result = run(&folder, &request.level, dir.as_deref()).map(|()| dir);
                        let _ = events.unbounded_send(Event::GameFinished { project_id, result });
                    })
            {
                *status = Status::Error {
                    error: error.to_string(),
                };
            }
        }
        true
    }

    pub fn finish(&mut self, project_id: String, result: Result<Option<PathBuf>, String>) {
        let status = match result {
            Ok(Some(dir)) => Status::Exported { dir },
            Ok(None) => Status::Idle,
            Err(error) => Status::Error { error },
        };
        self.states.insert(project_id, status);
    }
}

pub(crate) fn level_in_project(root: &Path, input: &Path) -> Result<PathBuf, String> {
    let root = root
        .canonicalize()
        .map_err(|error| format!("{}: {error}", root.display()))?;
    let level = root
        .join(input)
        .canonicalize()
        .map_err(|error| format!("{}: {error}", input.display()))?;
    let is_json = level
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"));
    if !level.starts_with(root) || !is_json || !level.is_file() {
        return Err("Choose a JSON file inside the project folder".into());
    }
    Ok(level)
}

fn argv(level: &Path, dir: Option<&Path>) -> Vec<OsString> {
    let mut args = Vec::new();
    if let Some(dir) = dir {
        args.extend(["--export".into(), dir.as_os_str().to_owned()]);
    }
    args.push(level.as_os_str().to_owned());
    args
}

fn run(root: &Path, level: &Path, dir: Option<&Path>) -> Result<(), String> {
    let level = level_in_project(root, level)?;
    let name = "ada-game";
    let program = crate::platform::process::require_program(name, "Game preview/export")?;
    let mut child = Command::new(program)
        .args(argv(&level, dir))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("{name}: {error}"))?;
    let Some(mut stderr) = child.stderr.take() else {
        return Err(format!("{name}: stderr pipe unavailable"));
    };
    let mut details = Vec::new();
    let read = (&mut stderr).take(8192).read_to_end(&mut details);
    // Drain the pipe even after the display limit so the child can always exit.
    let drain = io::copy(&mut stderr, &mut io::sink());
    drop(stderr);
    let status = child.wait().map_err(|error| error.to_string())?;
    read.and(drain.map(|_| ()))
        .map_err(|error| error.to_string())?;
    if status.success() {
        Ok(())
    } else {
        let text = String::from_utf8_lossy(&details);
        let error = text.trim();
        Err(if error.is_empty() {
            format!("{name}: {status}")
        } else {
            error.into()
        })
    }
}

