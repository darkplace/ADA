//! The project media library; the walk never blocks the UI thread.
//!
//! Each asset has a stable `id`: the first 16 lowercase hex characters of SHA-256 over its path
//! relative to the project folder, written with `/` separators (`assets/generated/20260101-x.png`).
//! The same relative path always yields the same id and two different relative paths differ by
//! construction. Moving or renaming a file changes its id; these ids name files, not bytes (the
//! legacy media store hashes content and keeps a JSON sidecar per asset, this walk classifies by
//! extension and never lists the sidecars).
//!
//! A generated asset's recipe (workflow, seed, sources, slice) lives in
//! `<project folder>/.ada/media/<id>.json` (see [`crate::recipe`]); the walk only visits `assets`,
//! `outputs`, `pixelvibing` and `media` and skips every entry that starts with `.`, so a sidecar is
//! never listed as an asset of its own.
//!
//! `media.url` resolves one of those ids back to the file the host can read. It only answers for a
//! file this same walk found: the id is never treated as a path, so a crafted id cannot leave the
//! project folder or follow a symlink.
//!
//! `media.bytes` is the same resolution for a view that cannot read a `file://` URL: it returns
//! the file's bytes as standard padded base64 and the `mime` the walk classified. The read is
//! bounded by [`MAX_BYTES`] and walks the path with `O_NOFOLLOW`, so a parent swapped for a symlink
//! after the walk cannot take it outside the project folder.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    io::Read,
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
    time::UNIX_EPOCH,
};

pub mod ops;

pub const COMMAND: &str = "assets.library";
/// `media.url { projectId, assetId }`: the file behind one id.
pub const URL: &str = "media.url";
/// `media.bytes { projectId, assetId }`: the bytes behind one id, for a view that draws them.
pub const BYTES: &str = "media.bytes";
/// Every post this module answers.
pub const COMMANDS: [&str; 3] = [COMMAND, URL, BYTES];

/// The largest file `media.bytes` returns, in bytes (16 MiB).
///
/// It is deliberately lower than `ada.examples.bytes`' 32 MiB: these bytes travel as one base64
/// string inside a host event, so the payload is ~4/3 the file size (≈21 MB here already) and the
/// bridge serialises it twice, in Rust and in the WebView. The legacy allowed 256 MiB only because
/// it crossed a binary IPC channel, and only for 3D models; a preview does not need that.
pub const MAX_BYTES: u64 = 16 * 1024 * 1024;

/// `main.error.mediaMissing` (`src/shared/locales/en.ts:2677`), the text the legacy throws when an
/// id no longer names a file of the library.
const MEDIA_MISSING: &str = "That file is no longer in the project's media library.";
/// `main.error.mediaTooLarge` (`src/shared/locales/en.ts:2712`), the text the legacy throws when a
/// file is past the library's cap.
const MEDIA_TOO_LARGE: &str = "The result is larger than the library accepts.";

/// The folders under a project folder that hold media. `pixelvibing` is the artist's own output
/// folder, which the legacy generation tray lists as source pictures. `media` is the legacy media
/// store: `media/{uploads,generated,thumbnails}/` holds the files, each with a `<id>.json` sidecar
/// next to it that records where it came from (`src/main/media/store.ts:6-11,97-101`). The sidecar
/// is not a medium and the legacy never lists it, so the walk skips it.
pub const ROOTS: [&str; 4] = ["assets", "outputs", "pixelvibing", "media"];

/// The most assets one listing returns; `media.url` is not capped.
pub const LIST_LIMIT: usize = 300;
/// How deep below a media root the walk goes.
pub const MAX_DEPTH: usize = 6;
/// The id length in characters.
pub const ID_LEN: usize = 16;

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// The kind of a file, by extension; `other` is anything the legacy media store does not classify.
pub(crate) fn kind(path: &Path) -> &'static str {
    match extension(path).as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "avif" | "bmp" | "svg" => "image",
        "wav" | "mp3" | "ogg" | "flac" | "m4a" | "opus" => "audio",
        "mp4" | "webm" | "mkv" | "mov" => "video",
        "glb" | "gltf" | "fbx" | "obj" => "model",
        "ttf" | "otf" | "woff" | "woff2" => "font",
        "zip" | "tar" | "gz" => "archive",
        _ => "other",
    }
}

/// Whether a file is a medium at all. A `*.json` sidecar or any other unclassified file is not:
/// the legacy library lists media files, never their metadata (`store.ts:108-129`).
fn is_media(path: &Path) -> bool {
    kind(path) != "other"
}

fn mime(path: &Path) -> &'static str {
    match extension(path).as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "wav" => "audio/wav",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        "flac" => "audio/flac",
        "m4a" => "audio/mp4",
        "opus" => "audio/opus",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "mov" => "video/quicktime",
        "glb" => "model/gltf-binary",
        "gltf" => "model/gltf+json",
        "fbx" => "application/octet-stream",
        "obj" => "text/plain",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "zip" => "application/zip",
        "tar" => "application/x-tar",
        "gz" => "application/gzip",
        _ => "application/octet-stream",
    }
}

/// One file of the library, already resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub id: String,
    pub path: PathBuf,
    pub name: String,
    pub kind: &'static str,
    pub mime: &'static str,
    pub bytes: u64,
    /// Unix timestamp in milliseconds, `0` when the file system does not say.
    pub mtime: u64,
}

impl Asset {
    pub fn to_json(&self) -> Value {
        let path = self.path.to_string_lossy();
        json!({
            "id": self.id,
            "path": path,
            "name": self.name,
            "kind": self.kind,
            "mime": self.mime,
            "bytes": self.bytes,
            // The field the existing consumers read; `bytes` is its explicit name.
            "size": self.bytes,
            "mtime": self.mtime,
        })
    }
}

struct Entry {
    asset: Asset,
    relative: String,
}

/// The id of a relative path with `/` separators.
pub fn id_of(relative: &str) -> String {
    let digest = Sha256::digest(relative.as_bytes());
    let mut out = String::with_capacity(ID_LEN);
    for byte in digest.iter().take(ID_LEN / 2) {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// `path` relative to `root`, with `/` separators. `None` when it is not below `root`.
pub fn relative_path(root: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(root).ok()?;
    let parts: Vec<String> = relative
        .components()
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect();
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// The asset a file is, when it lives under one of the media roots of `root`.
///
/// A file the extension does not classify (`*.json` sidecars, hidden or editor files) is not an
/// asset, so it can be neither listed nor resolved by id.
pub fn asset_at(root: &Path, path: &Path) -> Option<Asset> {
    let relative = relative_path(root, path)?;
    if !ROOTS.contains(&relative.split('/').next()?) || !is_media(path) {
        return None;
    }
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // `symlink_metadata` does not expose the reparse tag; any reparse attribute in a listing
        // is skipped conservatively. The read path re-checks the opened handle tag.
        if meta.file_attributes() & 0x400 != 0 {
            return None;
        }
    }
    Some(Asset {
        id: id_of(&relative),
        path: path.to_path_buf(),
        name: path.file_name()?.to_string_lossy().into_owned(),
        kind: kind(path),
        mime: mime(path),
        bytes: meta.len(),
        mtime: mtime_of(&meta),
    })
}

fn mtime_of(meta: &std::fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn walk(dir: &Path, root: &Path, depth: usize, assets: &mut Vec<Entry>) {
    let Ok(meta) = std::fs::symlink_metadata(dir) else {
        return;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Any reparse point (symlink, junction, mount point or unknown tag) stops the walk.
        let _ = meta;
        if meta.file_attributes() & 0x400 != 0 {
            return;
        }
    }
    #[cfg(not(windows))]
    {
        if meta.file_type().is_symlink() {
            return;
        }
    }
    if meta.is_dir() {
        if depth >= MAX_DEPTH {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            if !entry.file_name().to_string_lossy().starts_with('.') {
                walk(&entry.path(), root, depth + 1, assets);
            }
        }
    } else if let Some(asset) = asset_at(root, dir) {
        // `asset_at` already refuses anything that is not a regular file below a media root.
        let relative = relative_path(root, dir).unwrap_or_default();
        assets.push(Entry { asset, relative });
    }
}

/// One asset by id, over the same walk `assets.library` and `media.url` use. Not capped: an old
/// file is still resolvable even when the listing no longer shows it.
pub fn find(root: &Path, id: &str) -> Option<Asset> {
    collect(root, None).into_iter().find(|asset| asset.id == id)
}

/// Every asset of a project folder, newest first, uncapped.
pub(crate) fn all(root: &Path) -> Vec<Asset> {
    collect(root, None)
}

/// Every asset of a project folder, newest first. `limit` caps the answer after sorting.
fn collect(root: &Path, limit: Option<usize>) -> Vec<Asset> {
    let mut entries = Vec::new();
    for name in ROOTS {
        walk(&root.join(name), root, 0, &mut entries);
    }
    entries.sort_unstable_by(|a, b| {
        b.asset
            .mtime
            .cmp(&a.asset.mtime)
            .then_with(|| a.relative.cmp(&b.relative))
    });
    if let Some(limit) = limit {
        entries.truncate(limit);
    }
    entries.into_iter().map(|entry| entry.asset).collect()
}

/// The canonical project folder, or the reason the library cannot be read.
pub(crate) fn usable_root(folder: Option<&Path>) -> Result<PathBuf, &'static str> {
    let Some(folder) = folder else {
        return Err("Project not found or has no folder");
    };
    if folder.as_os_str().is_empty() || !folder.is_dir() {
        return Err("Project folder is missing");
    }
    std::fs::canonicalize(folder).map_err(|_| "Project folder is missing")
}

pub fn list(project_id: &Value, folder: Option<&Path>) -> Value {
    let empty = |reason| json!({"projectId": project_id, "assets": [], "reason": reason});
    let root = match usable_root(folder) {
        Ok(root) => root,
        Err(reason) => return empty(reason),
    };
    let mut thumbs = 0usize;
    let assets: Vec<Value> = collect(&root, Some(LIST_LIMIT))
        .iter()
        .map(|asset| {
            let mut json = asset.to_json();
            if let Some(rel) = relative_path(&root, &asset.path) {
                let rel = rel.trim_start_matches('/');
                if !rel.is_empty() {
                    json["assetUrl"] = json!(format!("asset:/{rel}"));
                }
            }
            if asset.kind == "image" && thumbs < THUMB_LIMIT {
                thumbs += 1;
                if let Some(thumb) = thumbnail(&root, asset) {
                    json["thumb"] = json!(thumb);
                }
            }
            json
        })
        .collect();
    json!({"projectId": project_id, "assets": assets})
}

/// How many images of one listing get a `thumb` (the newest ones).
pub const THUMB_LIMIT: usize = 16;
/// The longest side of a thumbnail, in pixels.
pub const THUMB_SIDE: u32 = 240;
/// Largest vector or already-small raster file inlined as-is when it cannot be rescaled.
const THUMB_INLINE_MAX: usize = 256 * 1024;

/// A `data:` URL preview of one image asset: a PNG scaled to at most [`THUMB_SIDE`] px for raster
/// images supported by `image` (PNG/JPEG/WebP/GIF), or the SVG itself as `data:image/svg+xml;base64,...`.
/// `None` (the listing then simply omits `thumb`) when the file cannot be read, is past
/// [`MAX_BYTES`] or does not decode.
pub(crate) fn thumbnail(root: &Path, asset: &Asset) -> Option<String> {
    let bytes = read_bytes(root, asset).ok()?;
    if asset.mime == "image/svg+xml" {
        return Some(format!(
            "data:image/svg+xml;base64,{}",
            STANDARD.encode(bytes)
        ));
    }
    let format = match asset.mime {
        "image/png" => Some(image::ImageFormat::Png),
        "image/jpeg" => Some(image::ImageFormat::Jpeg),
        "image/webp" => Some(image::ImageFormat::WebP),
        "image/gif" => Some(image::ImageFormat::Gif),
        _ => None,
    };
    let decoded = match format {
        Some(fmt) => image::load_from_memory_with_format(&bytes, fmt).ok(),
        None => image::load_from_memory(&bytes).ok(),
    };
    if let Some(image) = decoded {
        let small = image.thumbnail(THUMB_SIDE, THUMB_SIDE);
        let mut out = std::io::Cursor::new(Vec::new());
        small.write_to(&mut out, image::ImageFormat::Png).ok()?;
        return Some(format!(
            "data:image/png;base64,{}",
            STANDARD.encode(out.into_inner())
        ));
    }
    if format.is_none() && bytes.len() <= THUMB_INLINE_MAX {
        return Some(format!(
            "data:{};base64,{}",
            asset.mime,
            STANDARD.encode(bytes)
        ));
    }
    None
}

/// `media.url`: the host-readable file behind one id, or the reason it is not there.
pub fn url_reply(project_id: &Value, folder: Option<&Path>, asset_id: &str) -> Value {
    url_reply_with_base(project_id, folder, asset_id, None)
}

/// `media.url` with optional loopback HTTP `httpUrl` alongside `path` and `url`.
pub fn url_reply_with_base(
    project_id: &Value,
    folder: Option<&Path>,
    asset_id: &str,
    media_base_url: Option<&str>,
) -> Value {
    let asset_id = asset_id.trim();
    let failure = |reason: String| {
        json!({"ok": false, "projectId": project_id, "id": asset_id, "error": reason})
    };
    if asset_id.is_empty() {
        return failure("an asset id is required".into());
    }
    let root = match usable_root(folder) {
        Ok(root) => root,
        Err(reason) => return failure(reason.into()),
    };
    let Some(asset) = collect(&root, None).into_iter().find(|a| a.id == asset_id) else {
        return failure(format!(
            "no asset {asset_id} in this project's media library"
        ));
    };
    if !asset.path.is_file() {
        return failure(format!(
            "the file behind {asset_id} is missing: {}",
            asset.path.display()
        ));
    }
    let mut reply = asset.to_json();
    reply["ok"] = json!(true);
    reply["projectId"] = project_id.clone();
    if let Ok(url) = url::Url::from_file_path(&asset.path) {
        reply["url"] = json!(url.as_str());
    }
    if let Some(rel) = relative_path(&root, &asset.path) {
        let rel = rel.trim_start_matches('/');
        if !rel.is_empty() {
            reply["assetUrl"] = json!(format!("asset:/{rel}"));
        }
    }
    if let Some(base) = media_base_url
        && let Some(pid) = project_id.as_str().map(str::trim).filter(|s| !s.is_empty())
    {
        reply["httpUrl"] = json!(crate::media_http::project_media_url(base, pid, &asset.id));
    }
    reply
}

/// `media.bytes`: the bytes of one asset as standard padded base64, with its `mime`.
///
/// The asset is resolved over the same walk [`list`] and [`url_reply`] use, so an id is never
/// treated as a path. The file is then opened component by component with `O_NOFOLLOW`, so a
/// symlink that appeared after the walk cannot take the read outside the project folder. At most
/// [`MAX_BYTES`] are read; a file that grew past the cap after the walk is stopped while reading,
/// never after loading it all.
///
/// The answer is `{ ok: true, projectId, assetId, mime, base64 }`, or `{ ok: false, projectId,
/// assetId, error }` with `main.error.mediaMissing` when the id names no file of the library,
/// `main.error.mediaTooLarge` when the file is past the cap, and a readable reason for any other
/// refusal.
pub fn bytes_reply(project_id: &Value, folder: Option<&Path>, asset_id: &str) -> Value {
    let asset_id = asset_id.trim();
    let failure = |reason: &str| {
        json!({"ok": false, "projectId": project_id, "assetId": asset_id, "error": reason})
    };
    if asset_id.is_empty() {
        return failure("an asset id is required");
    }
    let root = match usable_root(folder) {
        Ok(root) => root,
        Err(reason) => return failure(reason),
    };
    let Some(asset) = collect(&root, None).into_iter().find(|a| a.id == asset_id) else {
        return failure(MEDIA_MISSING);
    };
    match read_bytes(&root, &asset) {
        Ok(bytes) => json!({
            "ok": true,
            "projectId": project_id,
            "assetId": asset_id,
            "mime": asset.mime,
            "base64": STANDARD.encode(bytes),
        }),
        Err(ReadError::Missing) => failure(MEDIA_MISSING),
        Err(ReadError::TooLarge) => failure(MEDIA_TOO_LARGE),
        Err(ReadError::Unsafe(reason)) => failure(reason),
    }
}

/// Why [`read_bytes`] refused a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadError {
    /// The file is no longer there (or never was a regular file).
    Missing,
    /// It is larger than [`MAX_BYTES`].
    TooLarge,
    /// The path left the project folder or went through a symlink.
    Unsafe(&'static str),
}

/// Reads one asset below `root` without trusting any component of its path.
///
/// `O_NOFOLLOW` on every component, from the canonical project folder down, is the same walk
/// `examples_bytes` does: canonicalization alone would accept a link that was planted between the
/// library walk and this read.
fn read_bytes(root: &Path, asset: &Asset) -> Result<Vec<u8>, ReadError> {
    let Some(relative) = relative_path(root, &asset.path) else {
        return Err(ReadError::Unsafe("the asset is outside the project folder"));
    };
    let components: Vec<_> = Path::new(&relative).components().collect();
    if components.is_empty()
        || components
            .iter()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(ReadError::Unsafe(
            "the asset path must stay inside the project folder",
        ));
    }
    let root_meta = std::fs::symlink_metadata(root).map_err(|_| ReadError::Missing)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if root_meta.file_attributes() & 0x400 != 0 {
            return Err(ReadError::Unsafe("the project folder is a symlink"));
        }
    }
    #[cfg(not(windows))]
    {
        if root_meta.file_type().is_symlink() {
            return Err(ReadError::Unsafe("the project folder is a symlink"));
        }
    }
    let parts: Vec<&std::ffi::OsStr> = components
        .iter()
        .filter_map(|c| match c {
            Component::Normal(name) => Some(*name),
            _ => None,
        })
        .collect();
    let file = crate::platform::fs::open_confined_components_read(root, &parts).map_err(|error| {
        if crate::platform::fs::is_eloop(&error) {
            ReadError::Unsafe("the asset path goes through a symlink")
        } else {
            ReadError::Missing
        }
    })?;
    let metadata = file.metadata().map_err(|_| ReadError::Missing)?;
    if !metadata.is_file() {
        return Err(ReadError::Missing);
    }
    if metadata.len() > MAX_BYTES {
        return Err(ReadError::TooLarge);
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ReadError::Missing)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(ReadError::TooLarge);
    }
    Ok(bytes)
}

#[derive(Default)]
pub struct Library {
    busy: Arc<Mutex<HashSet<String>>>,
}

struct Flight {
    busy: Arc<Mutex<HashSet<String>>>,
    key: String,
}
impl Drop for Flight {
    fn drop(&mut self) {
        self.busy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.key);
    }
}

impl Library {
    fn run(
        &self,
        key: String,
        work: impl FnOnce() -> Value + Send + 'static,
        deliver: impl FnOnce(Value) + Send + 'static,
    ) -> bool {
        if !self
            .busy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key.clone())
        {
            return false;
        }
        let flight = Flight {
            busy: self.busy.clone(),
            key,
        };
        std::thread::Builder::new()
            .name(COMMAND.into())
            .spawn(move || {
                let _flight = flight;
                deliver(work());
            })
            .is_ok()
    }

    pub fn start(
        &self,
        project_id: Value,
        folder: Option<PathBuf>,
        deliver: impl FnOnce(Value) + Send + 'static,
    ) -> bool {
        let key = format!("list:{project_id}");
        self.run(
            key,
            move || list(&project_id, folder.as_deref()),
            deliver,
        )
    }

    /// Resolves `media.url` off the UI thread; one lookup per project and id at a time.
    pub fn resolve(
        &self,
        project_id: Value,
        asset_id: String,
        folder: Option<PathBuf>,
        deliver: impl FnOnce(Value) + Send + 'static,
    ) -> bool {
        self.resolve_with_base(project_id, asset_id, folder, None, deliver)
    }

    /// Resolves `media.url` off the UI thread with an optional loopback HTTP `httpUrl`.
    pub fn resolve_with_base(
        &self,
        project_id: Value,
        asset_id: String,
        folder: Option<PathBuf>,
        media_base_url: Option<String>,
        deliver: impl FnOnce(Value) + Send + 'static,
    ) -> bool {
        let key = format!("url:{project_id}:{asset_id}");
        self.run(
            key,
            move || {
                url_reply_with_base(
                    &project_id,
                    folder.as_deref(),
                    &asset_id,
                    media_base_url.as_deref(),
                )
            },
            deliver,
        )
    }

    /// Resolves `media.bytes` off the UI thread; one read per project and id at a time, and a
    /// second request while the first is in flight is refused rather than queued.
    pub fn bytes(
        &self,
        project_id: Value,
        asset_id: String,
        folder: Option<PathBuf>,
        deliver: impl FnOnce(Value) + Send + 'static,
    ) -> bool {
        let key = format!("bytes:{project_id}:{asset_id}");
        self.run(
            key,
            move || bytes_reply(&project_id, folder.as_deref(), &asset_id),
            deliver,
        )
    }
}

