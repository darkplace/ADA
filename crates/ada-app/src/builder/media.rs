//! Importing build files into the project's media library (`builder.media.import`).
//!
//! Command, view to app (a post): `builder.media.import { projectId, taskId?, paths }` copies every
//! chosen file of the build into `<project>/media/generated/`, records its library entry and writes
//! the provenance sidecar `<project>/.ada/media/<assetId>.json` (see [`crate::recipe`]).
//!
//! * Every source must be a regular file inside the project folder once canonicalized: a path with
//!   a `..` component, one that resolves outside the project folder or one that only reaches it
//!   through a symlink pointing out is refused, and nothing is copied.
//! * The copy is content-addressed: the first 16 hex characters of SHA-256 prefix its file name, and
//!   a copy of the same SHA-256 already in `media/generated/` is reused, so the same bytes imported
//!   twice are one asset. The asset id is the library id of the copy (the path-derived id of
//!   [`crate::library`]), never the hash.
//! * The sidecar names the original path relative to the project and, when the post carried it, the
//!   task. It carries no recipe: an import is not a generation, and an empty recipe is never
//!   invented.
//!
//! Event, app to view: `builder.media`, one object per post, always:
//!
//! ```json
//! { "projectId": "p1",
//!   "imported": [{ "id": "…", "name": "…", "path": "…", "kind": "image", "mime": "image/png",
//!                  "bytes": 1234, "size": 1234, "mtime": 1763000000000, "sha256": "…",
//!                  "source": "build/out/icon.png", "deduped": false }] }
//! { "projectId": "p1", "error": { "code": "rejected" | "failed", "message": "why" } }
//! ```
//!
//! `rejected` means the post itself was refused (no project, a project without a folder, no paths, a
//! path outside the project, a folder or a file that is not a medium, a request already in flight);
//! `failed` means the copy or the sidecar could not be written. The whole post runs on a thread of
//! its own, so the UI thread never waits for a disk.
use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::library;
use crate::recipe;

pub const COMMAND: &str = "builder.media.import";
/// The event every post is answered with (see the module docs).
pub const EVENT: &str = "builder.media";
pub const COMMANDS: [&str; 1] = [COMMAND];

/// The folder, below the project folder, an import writes to.
pub const DIR: [&str; 2] = ["media", "generated"];
/// The hex characters of SHA-256 that prefix an imported file and dedupe it.
const KEY_LEN: usize = 16;
/// The longest original file name an import keeps, in characters, extension included.
const NAME_CHARS: usize = 120;

/// `builder.media.import` data.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    project_id: String,
    #[serde(default)]
    task_id: Option<String>,
    paths: Vec<String>,
}

/// One source of the post, already validated.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Source {
    path: PathBuf,
    /// The original path relative to the project folder, with `/` separators.
    relative: String,
}

/// One file the post imported or reused.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Imported {
    asset: library::Asset,
    sha256: String,
    source: String,
    deduped: bool,
}

impl Imported {
    fn to_json(&self) -> Value {
        let mut entry = self.asset.to_json();
        if let Some(map) = entry.as_object_mut() {
            map.insert("sha256".into(), json!(self.sha256));
            map.insert("source".into(), json!(self.source));
            map.insert("deduped".into(), json!(self.deduped));
        }
        entry
    }
}

fn rejected(project_id: &str, message: impl Into<String>) -> Value {
    json!({
        "projectId": project_id,
        "error": { "code": "rejected", "message": message.into() },
    })
}

fn failed(project_id: &str, message: impl Into<String>) -> Value {
    json!({
        "projectId": project_id,
        "error": { "code": "failed", "message": message.into() },
    })
}

/// `builder.media.import`: validates every path first and only then copies, so a path the project
/// does not own never leaves a partial import behind.
pub fn import(data: &Value, folder: Option<&Path>) -> Value {
    let project_id = data
        .get("projectId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    let request = match serde_json::from_value::<Request>(data.clone()) {
        Ok(request) => request,
        Err(error) => return rejected(&project_id, format!("malformed {COMMAND}: {error}")),
    };
    let project_id = request.project_id.trim().to_owned();
    if project_id.is_empty() {
        return rejected("", "projectId is required");
    }
    let root = match library::usable_root(folder) {
        Ok(root) => root,
        Err(reason) => return rejected(&project_id, reason),
    };
    if request.paths.is_empty() {
        return rejected(&project_id, "at least one path is required");
    }
    let task_id = request
        .task_id
        .as_deref()
        .map(str::trim)
        .filter(|task_id| !task_id.is_empty());
    let sources = match validate(&root, &request.paths) {
        Ok(sources) => sources,
        Err(reason) => return rejected(&project_id, reason),
    };
    let dir = match prepare(&root) {
        Ok(dir) => dir,
        Err(reason) => return failed(&project_id, reason),
    };
    let mut imported = Vec::with_capacity(sources.len());
    for source in sources {
        match copy(&root, &dir, &source, task_id) {
            Ok(entry) => imported.push(entry.to_json()),
            Err(reason) => return failed(&project_id, reason),
        }
    }
    json!({ "projectId": project_id, "imported": imported })
}

/// Every path of the post, checked against the project folder before anything is written.
fn validate(root: &Path, paths: &[String]) -> Result<Vec<Source>, String> {
    let mut seen = HashSet::new();
    let mut sources = Vec::new();
    for raw in paths {
        let raw = raw.trim();
        if raw.is_empty() {
            return Err("every path must be non-empty".into());
        }
        if Path::new(raw)
            .components()
            .any(|component| matches!(component, Component::ParentDir))
        {
            return Err(format!("{raw} must stay inside the project folder"));
        }
        let path =
            fs::canonicalize(raw).map_err(|error| format!("cannot resolve {raw}: {error}"))?;
        if path == root || !path.starts_with(root) {
            return Err(format!("{raw} is outside the project folder"));
        }
        let meta =
            fs::metadata(&path).map_err(|error| format!("cannot read {raw}: {error}"))?;
        if !meta.is_file() {
            return Err(format!("{raw} is not a file"));
        }
        if library::kind(&path) == "other" {
            return Err(format!("{raw} is not a media file"));
        }
        if !seen.insert(path.clone()) {
            continue;
        }
        let relative = library::relative_path(root, &path)
            .ok_or_else(|| format!("{raw} is outside the project folder"))?;
        sources.push(Source { path, relative });
    }
    Ok(sources)
}

/// The `media/generated` folder, created on first use and resolved inside the project folder.
fn prepare(root: &Path) -> Result<PathBuf, String> {
    let dir = DIR
        .iter()
        .fold(root.to_path_buf(), |path, part| path.join(part));
    fs::create_dir_all(&dir)
        .map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
    let resolved = fs::canonicalize(&dir)
        .map_err(|error| format!("cannot resolve {}: {error}", dir.display()))?;
    if !resolved.starts_with(root) {
        return Err(format!(
            "{} resolves to {}, outside the project folder",
            dir.display(),
            resolved.display()
        ));
    }
    Ok(resolved)
}

/// Copies one validated source into `dir`, reusing the copy of the same bytes when it is there.
fn copy(root: &Path, dir: &Path, source: &Source, task_id: Option<&str>) -> Result<Imported, String> {
    let name = safe_name(
        source
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("file"),
    );
    let temp = dir.join(format!(".import-{}.part", uuid::Uuid::new_v4()));
    fs::copy(&source.path, &temp)
        .map_err(|error| format!("cannot copy {}: {error}", source.path.display()))?;
    let outcome = (|| {
        let sha256 = sha256_file(&temp)?;
        let key: String = sha256.chars().take(KEY_LEN).collect();
        if let Some(existing) = existing(dir, &key, &sha256) {
            fs::remove_file(&temp).ok();
            let asset = library::asset_at(root, &existing)
                .ok_or_else(|| format!("{} is not a media asset", existing.display()))?;
            return Ok(Imported {
                asset,
                sha256,
                source: source.relative.clone(),
                deduped: true,
            });
        }
        let destination = destination(dir, &key, &name);
        fs::rename(&temp, &destination)
            .map_err(|error| format!("cannot write {}: {error}", destination.display()))?;
        let asset = library::asset_at(root, &destination)
            .ok_or_else(|| format!("{} is not a media asset", destination.display()))?;
        let sidecar = recipe::Imported {
            source: &source.relative,
            sha256: &sha256,
            task_id,
        };
        if let Err(reason) = recipe::write_imported(root, &asset.id, &sidecar) {
            fs::remove_file(&destination).ok();
            return Err(reason);
        }
        Ok(Imported {
            asset,
            sha256,
            source: source.relative.clone(),
            deduped: false,
        })
    })();
    if outcome.is_err() {
        fs::remove_file(&temp).ok();
    }
    outcome
}

/// A regular file of `dir` whose name starts with `<key>-` and whose bytes hash to `sha256`: the
/// copy of the same content. The prefix is the legacy's short key, so the full hash decides; a
/// planted file the library does not classify is not a copy of anything and is skipped.
fn existing(dir: &Path, key: &str, sha256: &str) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with(key) || name.as_bytes().get(key.len()) != Some(&b'-') {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_file() || library::kind(&path) == "other" {
            continue;
        }
        if sha256_file(&path).ok().as_deref() == Some(sha256) {
            return Some(path);
        }
    }
    None
}

/// The destination for a copy: `<key>-<name>`, with a counter when that name is already taken (the
/// only way it can be is another content that shares the 16-character key; it is never overwritten).
fn destination(dir: &Path, key: &str, name: &str) -> PathBuf {
    let first = dir.join(format!("{key}-{name}"));
    if fs::symlink_metadata(&first).is_err() {
        return first;
    }
    for count in 2..1_000 {
        let candidate = dir.join(format!("{key}-{count}-{name}"));
        if fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
    dir.join(format!("{key}-{}-{name}", uuid::Uuid::new_v4()))
}

/// A file name that is safe to store: no separators, no control characters, one dash per run and a
/// bounded length that keeps the extension (`safeMediaName`, `src/main/media/store.ts:87-94`).
fn safe_name(name: &str) -> String {
    let mut out = String::new();
    for character in name.chars() {
        if character.is_control() {
            continue;
        }
        if character.is_alphanumeric() || matches!(character, '.' | '_' | '-') {
            out.push(character);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let trimmed = out.trim_start_matches(['-', '.']).trim_end_matches('-');
    let cut: String = trimmed
        .chars()
        .skip(trimmed.chars().count().saturating_sub(NAME_CHARS))
        .collect();
    if cut.is_empty() {
        "file".into()
    } else {
        cut
    }
}

/// The lowercase hex SHA-256 of a file, read in chunks so a large artifact is never held in memory.
fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file =
        fs::File::open(path).map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The imports in flight, one per project. Cheap to clone.
#[derive(Clone, Default)]
pub struct Importer {
    active: Arc<Mutex<HashSet<String>>>,
}

/// A project's import being in flight; dropping it (also on a panic) frees the project.
struct Flight {
    active: Arc<Mutex<HashSet<String>>>,
    project_id: String,
}

impl Drop for Flight {
    fn drop(&mut self) {
        locked(&self.active).remove(&self.project_id);
    }
}

impl Importer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_running(&self, project_id: &str) -> bool {
        locked(&self.active).contains(project_id)
    }

    /// Runs one post on its own thread; `false` when this project already has one in flight, so two
    /// imports never write the same folder at once. `folder` is the project folder the shell
    /// resolved from the id.
    pub fn start(
        &self,
        project_id: String,
        folder: Option<PathBuf>,
        data: Value,
        deliver: impl FnOnce(Value) + Send + 'static,
    ) -> bool {
        if !locked(&self.active).insert(project_id.clone()) {
            return false;
        }
        let flight = Flight {
            active: self.active.clone(),
            project_id,
        };
        std::thread::Builder::new()
            .name("builder-media".into())
            .spawn(move || {
                let _flight = flight;
                deliver(import(&data, folder.as_deref()));
            })
            .is_ok()
    }
}

