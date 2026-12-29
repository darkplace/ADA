//! The library's write side: `media.upload`, `media.remove`, `media.style.get|save` and
//! `media.frame` (legacy `src/main/media/store.ts`: `addUpload`, `removeMedia`, the project style
//! and the video poster).
//!
//! Every command runs on its own worker thread (rule 45) and answers with a host event. The
//! correlation `requestId` is echoed only when the view posted one. A command that writes asks
//! the library to list again afterwards: the refreshed `assets.library` event follows the answer.
//! An asset is always named by the id the library walk gives it ([`super::find`]); a path from the
//! view is never trusted, and no operation follows a symlink out of the project folder.
//!
//! * `media.upload` `{ requestId?, projectId, sourcePath, name? }` copies one regular file (no
//!   symlink, at most [`MAX_UPLOAD`]) to `<project>/media/uploads/<id><ext>`, where `<id>` is the
//!   first 16 hex characters of the content's SHA-256, and writes `<id>.json` beside it (mode
//!   `0600`). The same content of the same kind is one asset: a second upload answers with the
//!   first. Event `media.upload` `{ requestId?, projectId, asset }`; `asset` is the library's
//!   record (its `id` is the library id, the one `media.remove` and `media.url` take) plus
//!   `sha256`, `origin`, `createdAt` and `deduplicated`. The sidecar keeps the legacy record
//!   (`id` is the content id, `file` and `sidecar` are relative to `<project>/media`).
//! * `media.remove` `{ requestId?, projectId, assetId }` deletes the file, its sidecars
//!   (`media/{uploads,generated}/<id>.json`, `.ada/media/<assetId>.json`) and the video poster. A
//!   file another sidecar still names stays. Event `media.remove`
//!   `{ requestId?, projectId, assetId, removed, shared? }`.
//! * `media.style.get` `{ requestId?, projectId }` and `media.style.save` `{ requestId?, projectId,
//!   style }` read and write `<project>/asset-style.json` (mode `0600`), the file the UI kit export
//!   reads. A `null`, empty or blank style removes the file. Event `media.style`
//!   `{ requestId?, projectId, style }`, `style` being `null` when there is none.
//! * `media.frame` `{ requestId?, projectId, assetId }` extracts the first frame of a video to
//!   `<project>/media/thumbnails/<assetId>.png` with `ffmpeg` (no shell, 15 s) and reuses it while
//!   it is newer than the video. Event `media.frame` `{ requestId?, projectId, assetId, path,
//!   poster, posterId }` (`poster` is the `file://` URL, `posterId` the library id of the PNG) or
//!   `{ requestId?, projectId, assetId, error }` when `ffmpeg` is missing or fails.
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{Asset, MEDIA_MISSING, asset_at, find, id_of, relative_path, usable_root};

pub const UPLOAD: &str = "media.upload";
pub const REMOVE: &str = "media.remove";
pub const STYLE_GET: &str = "media.style.get";
pub const STYLE_SAVE: &str = "media.style.save";
pub const FRAME: &str = "media.frame";
/// The event both style commands answer with.
pub const STYLE_EVENT: &str = "media.style";
/// Every post this module answers.
pub const COMMANDS: [&str; 5] = [UPLOAD, REMOVE, STYLE_GET, STYLE_SAVE, FRAME];

/// The largest file an upload accepts (legacy `512 * 1024 * 1024`).
pub const MAX_UPLOAD: u64 = 512 * 1024 * 1024;
/// How long `ffmpeg` may take to extract one frame.
pub const FRAME_TIMEOUT: Duration = Duration::from_secs(15);
/// The largest `asset-style.json` the commands read or write.
pub const STYLE_MAX: usize = 64 * 1024;
/// The largest sidecar the scans read.
const SIDECAR_MAX: u64 = 1024 * 1024;

/// How a worker thread hands a host event back to the shell.
pub type Emit = Arc<dyn Fn(&'static str, Value) + Send + Sync>;

/// One writer at a time: a dedup check and the copy that follows must not interleave.
static WRITE: Mutex<()> = Mutex::new(());

fn lock() -> std::sync::MutexGuard<'static, ()> {
    WRITE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The event name each command answers with.
pub fn event_name(action: &str) -> &'static str {
    match action {
        UPLOAD => UPLOAD,
        REMOVE => REMOVE,
        STYLE_GET | STYLE_SAVE => STYLE_EVENT,
        _ => FRAME,
    }
}

/// `{ requestId?, projectId, ...fields }`.
fn event(data: &Value, fields: Value) -> Value {
    let mut out = json!({ "projectId": data.get("projectId").cloned().unwrap_or(Value::Null) });
    if let Some(id) = data.get("requestId").filter(|id| !id.is_null()) {
        out["requestId"] = id.clone();
    }
    if let (Some(out), Some(fields)) = (out.as_object_mut(), fields.as_object()) {
        for (key, value) in fields {
            out.insert(key.clone(), value.clone());
        }
    }
    out
}

fn failure(data: &Value, extra: Value, error: impl Into<String>) -> Value {
    let mut fields = extra;
    fields["error"] = json!(error.into());
    event(data, fields)
}

fn text<'a>(data: &'a Value, key: &str) -> &'a str {
    data.get(key).and_then(Value::as_str).map(str::trim).unwrap_or("")
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// A filename that is safe to store: no separators, no control characters, a bounded length
/// (legacy `safeMediaName`).
pub fn safe_media_name(name: &str) -> String {
    let normalized = name.replace('\\', "/");
    let base = normalized.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    let mut cleaned = String::new();
    let mut in_run = false;
    for c in base
        .chars()
        .filter(|c| !matches!(*c as u32, 0..=0x1f | 0x7f..=0x9f))
    {
        if c.is_alphanumeric() || matches!(c, '.' | '_' | '-') {
            cleaned.push(c);
            in_run = false;
        } else if !in_run {
            cleaned.push('-');
            in_run = true;
        }
    }
    let trimmed = cleaned.trim_start_matches(['-', '.']).trim_end_matches('-');
    let count = trimmed.chars().count();
    let cut: String = trimmed.chars().skip(count.saturating_sub(120)).collect();
    if cut.is_empty() { "file".to_owned() } else { cut }
}

/// A plain folder below the project, created when it is missing. A symlink or a file in the way is
/// refused: nothing is ever written through one.
fn plain_dir(root: &Path, parts: &[&str]) -> Result<PathBuf, String> {
    let mut path = root.to_path_buf();
    for part in parts {
        path.push(part);
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {}
            Ok(_) => return Err(format!("{} is not a plain folder.", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(&path).map_err(|e| format!("Cannot create {}: {e}", path.display()))?;
            }
            Err(error) => return Err(format!("Cannot read {}: {error}", path.display())),
        }
    }
    Ok(path)
}

/// `relative` below `root`, checked component by component: no `..`, no symlink, and the leaf is
/// a regular file.
fn plain_file(root: &Path, relative: &str) -> Result<PathBuf, String> {
    let mut path = root.to_path_buf();
    let parts: Vec<Component<'_>> = Path::new(relative).components().collect();
    if parts.is_empty() || parts.iter().any(|part| !matches!(part, Component::Normal(_))) {
        return Err("The asset path must stay inside the project folder.".into());
    }
    for (index, part) in parts.iter().enumerate() {
        path.push(part);
        let meta = fs::symlink_metadata(&path).map_err(|_| MEDIA_MISSING.to_owned())?;
        if meta.file_type().is_symlink() {
            return Err("The asset path goes through a symlink.".into());
        }
        if index + 1 == parts.len() && !meta.is_file() {
            return Err(MEDIA_MISSING.into());
        }
    }
    Ok(path)
}

/// Writes `body` to `path` atomically with mode `0600`: a private temporary file beside it, then a
/// rename, so a reader never sees half a file and an existing symlink is replaced, not followed.
fn write_private(path: &Path, body: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let tmp = dir.join(format!(".{name}.{}.tmp", uuid::Uuid::new_v4().simple()));
    let result = (|| {
        let mut file = crate::platform::fs::open_options_with_mode(0o600)
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(body)?;
        file.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Removes its file on drop unless it was kept.
struct Scratch(Option<PathBuf>);

impl Scratch {
    fn keep(&mut self) {
        self.0 = None;
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            let _ = fs::remove_file(path);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// media.upload
// ---------------------------------------------------------------------------------------------

/// Opens `path` as a regular file without following a symlink at the leaf.
fn open_regular(path: &Path) -> Result<File, String> {
    crate::platform::fs::open_nofollow_nonblock_read(path).map_err(|error| {
        if crate::platform::fs::is_eloop(&error) {
            "A symbolic link cannot be attached.".to_owned()
        } else {
            format!("Cannot open {}: {error}", path.display())
        }
    })
}

/// Another asset with the same content and kind, from the sidecars of `uploads` and `generated`.
fn find_duplicate(root: &Path, sha256: &str, kind: &str) -> Option<Asset> {
    for dir in ["uploads", "generated"] {
        let Ok(entries) = fs::read_dir(root.join("media").join(dir)) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || !name.ends_with(".json") {
                continue;
            }
            let Some(record) = read_sidecar(&entry.path()) else {
                continue;
            };
            if record["sha256"] != sha256 || record["kind"] != kind {
                continue;
            }
            let Some(file) = record["file"].as_str().and_then(media_relative) else {
                continue;
            };
            if let Some(asset) = asset_at(root, &root.join("media").join(file)) {
                return Some(asset);
            }
        }
    }
    None
}

/// A sidecar's JSON, when it is a small regular file.
fn read_sidecar(path: &Path) -> Option<Value> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > SIDECAR_MAX {
        return None;
    }
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

/// A sidecar's `file` as a clean path relative to `<project>/media`, or `None`.
fn media_relative(file: &str) -> Option<String> {
    let file = file.replace('\\', "/");
    let file = file.trim_start_matches("./");
    let ok = !file.is_empty()
        && Path::new(file)
            .components()
            .all(|part| matches!(part, Component::Normal(_)));
    ok.then(|| file.to_owned())
}

fn upload_asset(data: &Value, folder: Option<&Path>, max_bytes: u64) -> Result<Value, String> {
    let source = text(data, "sourcePath");
    if source.is_empty() {
        return Err("A file to attach is required.".into());
    }
    let source = Path::new(source);
    if !source.is_absolute() {
        return Err("The file to attach must be an absolute path.".into());
    }
    let root = usable_root(folder).map_err(str::to_owned)?;
    let name = safe_media_name(
        data.get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.trim().is_empty())
            .or_else(|| source.file_name().and_then(OsStr::to_str))
            .unwrap_or(""),
    );
    let kind = super::kind(Path::new(&name));
    if kind == "other" {
        return Err("That file type is not a media file the library accepts.".into());
    }
    let mime = super::mime(Path::new(&name));
    let _guard = lock();
    let input = open_regular(source)?;
    let meta = input.metadata().map_err(|e| format!("Cannot read {}: {e}", source.display()))?;
    if !meta.is_file() {
        return Err("Only a file can be attached.".into());
    }
    if meta.len() > max_bytes {
        return Err(format!(
            "The file is larger than {} MB.",
            max_bytes / 1024 / 1024
        ));
    }
    let uploads = plain_dir(&root, &["media", "uploads"])?;
    // One pass: the bytes that are hashed are the bytes that are stored.
    let tmp = uploads.join(format!(".upload-{}.tmp", uuid::Uuid::new_v4().simple()));
    let mut scratch = Scratch(Some(tmp.clone()));
    let mut output = crate::platform::fs::open_options_with_mode(0o600)
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|e| format!("Cannot write into the media folder: {e}"))?;
    let mut hasher = Sha256::new();
    let mut size = 0u64;
    let mut reader = input.take(max_bytes + 1);
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        let read = reader.read(&mut buffer).map_err(|e| format!("Cannot read the file: {e}"))?;
        if read == 0 {
            break;
        }
        size += read as u64;
        if size > max_bytes {
            return Err(format!("The file is larger than {} MB.", max_bytes / 1024 / 1024));
        }
        hasher.update(&buffer[..read]);
        output
            .write_all(&buffer[..read])
            .map_err(|e| format!("Cannot write into the media folder: {e}"))?;
    }
    output.sync_all().map_err(|e| format!("Cannot write into the media folder: {e}"))?;
    drop(output);
    let digest = hasher.finalize();
    let sha256: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    if let Some(existing) = find_duplicate(&root, &sha256, kind) {
        let mut asset = existing.to_json();
        asset["sha256"] = json!(sha256);
        asset["origin"] = json!("upload");
        asset["deduplicated"] = json!(true);
        return Ok(asset);
    }
    let id = &sha256[..super::ID_LEN];
    let ext = Path::new(&name)
        .extension()
        .and_then(OsStr::to_str)
        .map(|ext| format!(".{ext}"))
        .unwrap_or_default();
    let file = format!("{id}{ext}");
    let dest = uploads.join(&file);
    match fs::symlink_metadata(&dest) {
        // Content-addressed: a file already there under this name is this content.
        Ok(meta) if meta.is_file() => {}
        Ok(_) => return Err(format!("{} is not a plain file.", dest.display())),
        Err(_) => {
            fs::rename(&tmp, &dest).map_err(|e| format!("Cannot store the file: {e}"))?;
            scratch.keep();
        }
    }
    let created_at = now_ms();
    let rel_file = format!("uploads/{file}");
    let default_sidecar = uploads.join(format!("{id}.json"));
    let sidecar_name = match read_sidecar(&default_sidecar)
        .and_then(|record| record["file"].as_str().and_then(media_relative))
    {
        Some(other) if other != rel_file => format!("{id}-{kind}.json"),
        _ => format!("{id}.json"),
    };
    let record = json!({
        "id": id,
        "file": rel_file,
        "name": name,
        "kind": kind,
        "mime": mime,
        "bytes": size,
        "sha256": sha256,
        "origin": "upload",
        "source": source.display().to_string(),
        "createdAt": created_at,
        "sidecar": format!("uploads/{sidecar_name}"),
    });
    let body = serde_json::to_vec_pretty(&record).map_err(|e| e.to_string())?;
    write_private(&uploads.join(&sidecar_name), &body)
        .map_err(|e| format!("Cannot write the sidecar: {e}"))?;
    let asset = asset_at(&root, &dest).ok_or("The stored file is not in the media library.")?;
    let mut out = asset.to_json();
    out["sha256"] = json!(sha256);
    out["origin"] = json!("upload");
    out["createdAt"] = json!(created_at);
    out["deduplicated"] = json!(false);
    Ok(out)
}

/// `media.upload`: the event to send and whether the library changed.
pub fn upload_reply(data: &Value, folder: Option<&Path>) -> (Value, bool) {
    upload_reply_with(data, folder, MAX_UPLOAD)
}

fn upload_reply_with(data: &Value, folder: Option<&Path>, max_bytes: u64) -> (Value, bool) {
    match upload_asset(data, folder, max_bytes) {
        Ok(asset) => {
            let changed = asset["deduplicated"] == false;
            (event(data, json!({ "asset": asset })), changed)
        }
        Err(error) => (failure(data, json!({}), error), false),
    }
}

// ---------------------------------------------------------------------------------------------
// media.remove
// ---------------------------------------------------------------------------------------------

/// `<name>.json` files of `media/{uploads,generated}` that name `file` (relative to `media`),
/// split into the asset's own sidecars and whether another one still shares the file.
fn sidecars_of(root: &Path, file: &str, stem: &str, kind: &str) -> (Vec<PathBuf>, bool) {
    let own_dir = file.split('/').next().unwrap_or("");
    let kind_stem = format!("{stem}-{kind}");
    let mut own = Vec::new();
    let mut shared = false;
    for dir in ["uploads", "generated"] {
        let dir_path = root.join("media").join(dir);
        match fs::symlink_metadata(&dir_path) {
            Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {}
            _ => continue,
        }
        let Ok(entries) = fs::read_dir(&dir_path) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(entry_stem) = name.strip_suffix(".json").filter(|_| !name.starts_with('.')) else {
                continue;
            };
            let path = entry.path();
            let record = read_sidecar(&path);
            let named = record
                .as_ref()
                .and_then(|record| record["file"].as_str())
                .and_then(media_relative);
            let refers = named.as_deref() == Some(file);
            let own_name = dir == own_dir
                && (entry_stem == stem || (entry_stem == kind_stem && refers));
            if own_name && (refers || named.is_none()) && fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
                own.push(path);
            } else if refers {
                shared = true;
            }
        }
    }
    (own, shared)
}

fn remove_asset(data: &Value, folder: Option<&Path>) -> Result<(String, bool), String> {
    let asset_id = text(data, "assetId");
    if asset_id.is_empty() {
        return Err("An asset id is required.".into());
    }
    let root = usable_root(folder).map_err(str::to_owned)?;
    let _guard = lock();
    let asset = find(&root, asset_id).ok_or_else(|| MEDIA_MISSING.to_owned())?;
    let relative = relative_path(&root, &asset.path)
        .ok_or("The asset is outside the project folder.")?;
    let file = plain_file(&root, &relative)?;
    let (own, shared) = match relative.strip_prefix("media/") {
        Some(inside) => {
            let stem = Path::new(inside)
                .file_stem()
                .and_then(OsStr::to_str)
                .unwrap_or("");
            sidecars_of(&root, inside, stem, asset.kind)
        }
        None => (Vec::new(), false),
    };
    for sidecar in &own {
        let _ = fs::remove_file(sidecar);
    }
    if shared {
        return Ok((asset.id, true));
    }
    fs::remove_file(&file).map_err(|e| format!("Cannot delete the file: {e}"))?;
    // The recipe and the poster belong to the file: they go with it, and only as plain files.
    for leftover in [
        root.join(".ada").join("media").join(format!("{}.json", asset.id)),
        root.join("media").join("thumbnails").join(format!("{}.png", asset.id)),
    ] {
        let plain = leftover
            .parent()
            .and_then(|dir| fs::symlink_metadata(dir).ok())
            .is_some_and(|meta| meta.is_dir() && !meta.file_type().is_symlink());
        if plain && fs::symlink_metadata(&leftover).is_ok_and(|meta| meta.is_file()) {
            let _ = fs::remove_file(&leftover);
        }
    }
    Ok((asset.id, false))
}

/// `media.remove`: the event to send and whether the library changed.
pub fn remove_reply(data: &Value, folder: Option<&Path>) -> (Value, bool) {
    let asset_id = text(data, "assetId").to_owned();
    match remove_asset(data, folder) {
        Ok((_, shared)) => {
            let mut fields = json!({ "assetId": asset_id, "removed": true });
            if shared {
                fields["shared"] = json!(true);
            }
            (event(data, fields), true)
        }
        Err(error) => (
            failure(data, json!({ "assetId": asset_id, "removed": false }), error),
            false,
        ),
    }
}

// ---------------------------------------------------------------------------------------------
// media.style.get / media.style.save
// ---------------------------------------------------------------------------------------------

fn style_path(root: &Path) -> PathBuf {
    root.join("asset-style.json")
}

/// The stored style, or `null` when there is none (or it is not a plain JSON file).
/// Normalizes a legacy plain-string JSON file to `{ "text": "..." }` so `kit.rs` and the views
/// always observe one canonical shape.
fn read_style(root: &Path) -> Value {
    let path = style_path(root);
    let Ok(meta) = fs::symlink_metadata(&path) else {
        return Value::Null;
    };
    if !meta.is_file() || meta.len() > STYLE_MAX as u64 {
        return Value::Null;
    }
    let Some(parsed) = fs::read_to_string(&path)
        .ok()
        .and_then(|body| serde_json::from_str::<Value>(&body).ok())
    else {
        return Value::Null;
    };
    match parsed {
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                Value::Null
            } else {
                json!({ "text": trimmed })
            }
        }
        other => other,
    }
}

/// Extracts the plain text string from a canonical style value (`{ text }` or string).
fn style_text_of(style: &Value) -> &str {
    match style {
        Value::String(s) => s.as_str(),
        Value::Object(map) => map.get("text").and_then(Value::as_str).unwrap_or(""),
        _ => "",
    }
}

/// What `style` stores: `None` removes the file. A string is the style text, an object keeps its
/// fields (`text` must be a string), and anything blank is no style.
fn normalized_style(style: &Value) -> Result<Option<Value>, String> {
    match style {
        Value::Null => Ok(None),
        Value::String(text) => {
            let text = text.trim();
            Ok((!text.is_empty()).then(|| json!({ "text": text })))
        }
        Value::Object(fields) => {
            if let Some(text) = fields.get("text") {
                let Some(text) = text.as_str() else {
                    return Err("The style text must be a string.".into());
                };
                if text.trim().is_empty() && fields.len() == 1 {
                    return Ok(None);
                }
            }
            Ok((!fields.is_empty()).then(|| style.clone()))
        }
        _ => Err("The style must be an object, a string or null.".into()),
    }
}

fn style_reply_inner(action: &str, data: &Value, folder: Option<&Path>) -> Result<Value, String> {
    let root = usable_root(folder).map_err(str::to_owned)?;
    if action == STYLE_GET {
        return Ok(read_style(&root));
    }
    let raw = data
        .get("style")
        .or_else(|| data.get("text"))
        .unwrap_or(&Value::Null);
    let style = normalized_style(raw)?;
    let _guard = lock();
    let path = style_path(&root);
    match style {
        None => {
            match fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_file() || meta.file_type().is_symlink() => {
                    fs::remove_file(&path).map_err(|e| format!("Cannot clear the style: {e}"))?;
                }
                _ => {}
            }
            Ok(Value::Null)
        }
        Some(style) => {
            let body = serde_json::to_vec_pretty(&style).map_err(|e| e.to_string())?;
            if body.len() > STYLE_MAX {
                return Err("The style is too large.".into());
            }
            write_private(&path, &body).map_err(|e| format!("Cannot save the style: {e}"))?;
            Ok(style)
        }
    }
}

/// `media.style.get` and `media.style.save`: the `media.style` event.
pub fn style_reply(action: &str, data: &Value, folder: Option<&Path>) -> Value {
    match style_reply_inner(action, data, folder) {
        Ok(style) => {
            let text = style_text_of(&style).to_owned();
            event(data, json!({ "style": style, "text": text }))
        }
        Err(error) => failure(data, json!({}), error),
    }
}

// ---------------------------------------------------------------------------------------------
// media.frame
// ---------------------------------------------------------------------------------------------

/// The poster is fresh while it is a non-empty file at least as new as the video.
fn fresh_poster(poster: &Path, video: &Asset) -> bool {
    fs::symlink_metadata(poster).ok().is_some_and(|meta| {
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis() as u64);
        meta.is_file() && meta.len() > 0 && modified >= video.mtime
    })
}

/// Runs `program` with `args`, no shell, killing its process group at the deadline.
fn run_bounded(program: &OsStr, args: &[&OsStr], timeout: Duration) -> Result<(), String> {
    let mut command = Command::new(program);
    command.args(args);
    crate::platform::process::set_new_process_group(&mut command);
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                "ffmpeg is not installed.".to_owned()
            } else {
                format!("Cannot start ffmpeg: {error}")
            }
        })?;
    let started = Instant::now();
    let kill = |child: &mut std::process::Child| {
        crate::platform::process::kill_process_group(child.id());
        let _ = child.kill();
        let _ = child.wait();
    };
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => return Err("ffmpeg could not read a frame from that video.".into()),
            Ok(None) if started.elapsed() < timeout => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                kill(&mut child);
                return Err(format!("ffmpeg took longer than {} seconds.", timeout.as_secs()));
            }
            Err(error) => {
                kill(&mut child);
                return Err(format!("ffmpeg stopped unexpectedly: {error}"));
            }
        }
    }
}

fn frame_poster(
    data: &Value,
    folder: Option<&Path>,
    program: &OsStr,
    timeout: Duration,
) -> Result<(Value, bool), String> {
    let asset_id = text(data, "assetId");
    if asset_id.is_empty() {
        return Err("An asset id is required.".into());
    }
    let root = usable_root(folder).map_err(str::to_owned)?;
    let video = find(&root, asset_id).ok_or_else(|| MEDIA_MISSING.to_owned())?;
    if video.kind != "video" {
        return Err("Only a video has a poster frame.".into());
    }
    let relative = relative_path(&root, &video.path).ok_or("The asset is outside the project folder.")?;
    let source = plain_file(&root, &relative)?;
    let thumbnails = plain_dir(&root, &["media", "thumbnails"])?;
    let poster = thumbnails.join(format!("{}.png", video.id));
    let created = if fresh_poster(&poster, &video) {
        false
    } else {
        let tmp = thumbnails.join(format!(".{}.{}.tmp.png", video.id, uuid::Uuid::new_v4().simple()));
        let _scratch = Scratch(Some(tmp.clone()));
        let args: [&OsStr; 13] = [
            OsStr::new("-y"),
            OsStr::new("-v"),
            OsStr::new("error"),
            OsStr::new("-nostdin"),
            OsStr::new("-ss"),
            OsStr::new("0"),
            OsStr::new("-i"),
            source.as_os_str(),
            OsStr::new("-frames:v"),
            OsStr::new("1"),
            OsStr::new("-vf"),
            OsStr::new("scale=640:-1"),
            tmp.as_os_str(),
        ];
        run_bounded(program, &args, timeout)?;
        let made = fs::symlink_metadata(&tmp).is_ok_and(|meta| meta.is_file() && meta.len() > 0);
        if !made {
            return Err("ffmpeg could not read a frame from that video.".into());
        }
        fs::rename(&tmp, &poster).map_err(|e| format!("Cannot store the poster: {e}"))?;
        true
    };
    let url = url::Url::from_file_path(&poster)
        .map(|url| url.to_string())
        .map_err(|()| "The poster has no file URL.".to_owned())?;
    let fields = json!({
        "assetId": video.id,
        "path": poster.display().to_string(),
        "poster": url,
        "posterId": id_of(&format!("media/thumbnails/{}.png", video.id)),
    });
    Ok((fields, created))
}

/// `media.frame`: the event to send and whether the library changed. `ffmpeg` is resolved beside
/// ADA or on PATH; when neither has it the reply says it is not installed.
pub fn frame_reply(data: &Value, folder: Option<&Path>) -> (Value, bool) {
    let Some(ffmpeg) = crate::platform::process::sibling_or_path("ffmpeg") else {
        return (
            failure(
                data,
                json!({ "assetId": text(data, "assetId") }),
                "ffmpeg is not installed.",
            ),
            false,
        );
    };
    frame_reply_with(data, folder, ffmpeg.as_os_str(), FRAME_TIMEOUT)
}

fn frame_reply_with(
    data: &Value,
    folder: Option<&Path>,
    program: &OsStr,
    timeout: Duration,
) -> (Value, bool) {
    match frame_poster(data, folder, program, timeout) {
        Ok((fields, created)) => (event(data, fields), created),
        Err(error) => (
            failure(data, json!({ "assetId": text(data, "assetId") }), error),
            false,
        ),
    }
}

// ---------------------------------------------------------------------------------------------
// The shell's entry point
// ---------------------------------------------------------------------------------------------

/// Answers one post on its own thread, then lists the library again when it changed.
pub fn handle(action: &'static str, data: Value, folder: Option<PathBuf>, emit: Emit) {
    let name = event_name(action);
    let fallback = data.clone();
    let worker = emit.clone();
    let spawned = std::thread::Builder::new()
        .name("ada-media-ops".into())
        .spawn(move || {
            let (reply, changed) = match action {
                UPLOAD => upload_reply(&data, folder.as_deref()),
                REMOVE => remove_reply(&data, folder.as_deref()),
                STYLE_GET | STYLE_SAVE => (style_reply(action, &data, folder.as_deref()), false),
                _ => frame_reply(&data, folder.as_deref()),
            };
            worker(name, reply);
            if changed {
                let project = data.get("projectId").cloned().unwrap_or(Value::Null);
                worker(super::COMMAND, super::list(&project, folder.as_deref()));
            }
        });
    if let Err(error) = spawned {
        emit(name, failure(&fallback, json!({}), format!("Cannot start the media task: {error}")));
    }
}

