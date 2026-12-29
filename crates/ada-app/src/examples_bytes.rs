//! Read-only manifest asset transport. Client paths are never used.
use std::{
    io::{Cursor, Read},
    path::{Component, Path},
};

use ada_domain::ExampleAsset;
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{ImageFormat, codecs::jpeg::JpegEncoder};
use serde_json::{Value, json};

pub const COMMAND: &str = "ada.examples.bytes";
pub const MAX_BYTES: u64 = 32 * 1024 * 1024;
pub const MAX_THUMB_SOURCE_BYTES: u64 = 16 * 1024 * 1024;

const THUMB_RESIZE_THRESHOLD: usize = 48 * 1024;
const THUMB_SMALL_PNG_BYTES: usize = 96 * 1024;
const THUMB_MAX_UNDECODED_BYTES: usize = 4 * 1024 * 1024;
const THUMB_MAX_WIDTH: u32 = 320;
const THUMB_MAX_HEIGHT: u32 = 240;
const THUMB_JPEG_QUALITY: u8 = 82;

pub fn mime_for_path(name: &str) -> &'static str {
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("svg") => "image/svg+xml",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("ogg") => "audio/ogg",
        Some("glb") => "model/gltf-binary",
        _ => "application/octet-stream",
    }
}

pub fn reply(root: &Path, assets: &[ExampleAsset], request: &Value) -> Value {
    let mut result = json!({
        "requestId": request["requestId"],
        "id": request["id"],
        "which": request["which"],
    });
    match read(root, assets, request) {
        Ok((bytes, mime)) => {
            result["base64"] = json!(STANDARD.encode(bytes));
            result["mime"] = json!(mime);
        }
        Err(error) => result["error"] = json!(error),
    }
    result
}

fn is_raster_mime(mime: &str) -> bool {
    matches!(mime, "image/png" | "image/jpeg" | "image/webp" | "image/gif")
}

fn maybe_resize_thumb(
    bytes: Vec<u8>,
    mime: &'static str,
) -> Result<(Vec<u8>, &'static str), Box<dyn std::error::Error>> {
    if !is_raster_mime(mime) || bytes.len() <= THUMB_RESIZE_THRESHOLD {
        return Ok((bytes, mime));
    }
    match image::load_from_memory(&bytes) {
        Ok(img) => {
            let needs_resize = img.width() > THUMB_MAX_WIDTH || img.height() > THUMB_MAX_HEIGHT;
            let resized = if needs_resize {
                img.thumbnail(THUMB_MAX_WIDTH, THUMB_MAX_HEIGHT)
            } else {
                img
            };
            let mut out = Cursor::new(Vec::new());
            let use_png = resized.color().has_alpha()
                || (mime == "image/png" && !needs_resize && bytes.len() <= THUMB_SMALL_PNG_BYTES);
            if use_png {
                resized.write_to(&mut out, ImageFormat::Png)?;
                Ok((out.into_inner(), "image/png"))
            } else {
                let rgb = resized.to_rgb8();
                let mut encoder = JpegEncoder::new_with_quality(&mut out, THUMB_JPEG_QUALITY);
                encoder.encode(
                    rgb.as_raw(),
                    rgb.width(),
                    rgb.height(),
                    image::ExtendedColorType::Rgb8,
                )?;
                Ok((out.into_inner(), "image/jpeg"))
            }
        }
        Err(err) => {
            if bytes.len() <= THUMB_MAX_UNDECODED_BYTES {
                Ok((bytes, mime))
            } else {
                Err(format!("thumbnail decode failed for oversized asset: {err}").into())
            }
        }
    }
}

fn read(
    root: &Path,
    assets: &[ExampleAsset],
    request: &Value,
) -> Result<(Vec<u8>, &'static str), String> {
    let run = || -> Result<(Vec<u8>, &'static str), Box<dyn std::error::Error>> {
        let id = request["id"].as_str().ok_or("missing asset id")?;
        if request["requestId"]
            .as_str()
            .filter(|v| !v.is_empty())
            .is_none()
        {
            return Err("missing requestId".into());
        }
        let asset = assets
            .iter()
            .find(|a| a.id.as_str() == id)
            .ok_or("unknown asset id")?;
        let which = request["which"].as_str();
        let name = match which {
            Some("model") => asset.model.as_deref().ok_or("asset has no model")?,
            Some("file") => &asset.file,
            Some("poster") => asset.poster.as_deref().ok_or("asset has no poster")?,
            Some("thumb") => match asset.kind.as_str() {
                "image" | "gif" => &asset.file,
                "video" | "model" | "audio" => {
                    asset.poster.as_deref().ok_or("asset has no thumbnail")?
                }
                _ => return Err("asset has no thumbnail".into()),
            },
            _ => return Err("which must be model, file, poster or thumb".into()),
        };
        let components: Vec<_> = Path::new(name).components().collect();
        if components.is_empty()
            || components
                .iter()
                .any(|c| !matches!(c, Component::Normal(_)))
        {
            return Err("asset path must stay inside examplesDir".into());
        }
        if std::fs::symlink_metadata(root)?.file_type().is_symlink() {
            return Err("examplesDir is a symlink".into());
        }
        let canonical_root = root.canonicalize()?;
        let canonical_file = root.join(name).canonicalize()?;
        if !canonical_file.starts_with(&canonical_root) {
            return Err("asset is outside examplesDir".into());
        }
        // Walk descriptors with NOFOLLOW, including parents: canonicalization alone would
        // accept internal links and race with a parent being replaced by a link.
        let parts: Vec<&std::ffi::OsStr> = components
            .iter()
            .filter_map(|c| match c {
                Component::Normal(name) => Some(*name),
                _ => None,
            })
            .collect();
        let file = crate::platform::fs::open_confined_components_read(root, &parts)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err("asset is not a regular file".into());
        }
        let is_thumb = which == Some("thumb");
        let max_bytes = if is_thumb {
            MAX_THUMB_SOURCE_BYTES
        } else {
            MAX_BYTES
        };
        let max_error = if is_thumb {
            "thumbnail source exceeds 16 MiB"
        } else {
            "asset exceeds 32 MiB"
        };
        if metadata.len() > max_bytes {
            return Err(max_error.into());
        }
        let mut bytes = Vec::new();
        file.take(max_bytes + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > max_bytes {
            return Err(max_error.into());
        }
        let mime = mime_for_path(name);
        if is_thumb {
            maybe_resize_thumb(bytes, mime)
        } else {
            Ok((bytes, mime))
        }
    };
    run().map_err(|e| e.to_string())
}

