//! Where generated media lands: `<project folder>/assets/generated/`, never outside it.
//!
//! The folder is canonicalized and the destination is checked against it twice: before the
//! request (so a rejected destination costs no GPU time) and again after the directory exists
//! (so a symlink swapped in between cannot redirect the write). File names never contain a path
//! separator, and the file is created with `create_new`, which refuses to follow or replace
//! anything that already exists at that name.
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

use super::{Code, Failure};

/// The directory below the project folder.
pub const RELATIVE_DIR: [&str; 2] = ["assets", "generated"];
/// The slug length cap, in characters.
pub const SLUG_LEN: usize = 40;
/// The largest image accepted from ComfyUI. A larger body is a broken or hostile answer.
pub const MAX_IMAGE_BYTES: u64 = 256 * 1024 * 1024;
const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
const PNG_HEAD: usize = 24;
const MAX_SUFFIX: u32 = 10_000;

/// A project folder that exists and a destination inside it.
#[derive(Debug, Clone)]
pub struct Destination {
    root: PathBuf,
}

/// What was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    pub path: PathBuf,
    pub bytes: u64,
    pub width: u32,
    pub height: u32,
}

impl Destination {
    /// Checks the project folder and that `assets/generated` stays inside it, creating nothing.
    pub fn preflight(folder: Option<&str>) -> Result<Self, Failure> {
        let folder = folder.map(str::trim).unwrap_or_default();
        if folder.is_empty() {
            return Err(Failure::new(
                Code::NoProjectFolder,
                "the active project has no folder configured; set one in the project settings",
            ));
        }
        let root = fs::canonicalize(folder).map_err(|error| {
            Failure::new(
                Code::NoProjectFolder,
                format!("the project folder {folder} cannot be used: {error}"),
            )
        })?;
        if !root.is_dir() {
            return Err(Failure::new(
                Code::NoProjectFolder,
                format!("the project folder {folder} is not a directory"),
            ));
        }
        let destination = Self { root };
        destination.check_contained(false)?;
        Ok(destination)
    }

    /// The project folder the destination is inside, already canonical.
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn directory(&self) -> PathBuf {
        RELATIVE_DIR
            .iter()
            .fold(self.root.clone(), |path, part| path.join(part))
    }

    /// Resolves the destination and requires it to stay under the project folder. With `create`
    /// the directory is made first and the final, fully canonical path is the one checked;
    /// without it the deepest existing ancestor is.
    fn check_contained(&self, create: bool) -> Result<PathBuf, Failure> {
        // Check first, create second, check again: `create_dir_all` follows a symlink, so the
        // directories must not be made before the existing part of the path is known to be inside.
        let target = self.directory();
        let mut resolved = self.resolve_existing(&target)?;
        if create {
            if let Err(error) = fs::create_dir_all(&target) {
                return Err(Failure::new(
                    Code::SaveFailed,
                    format!("cannot create {}: {error}", target.display()),
                ));
            }
            resolved = self.resolve_existing(&target)?;
        }
        Ok(resolved)
    }

    /// Canonicalizes the deepest part of `target` that exists and requires it inside the root.
    fn resolve_existing(&self, target: &Path) -> Result<PathBuf, Failure> {
        let mut probe = target;
        while fs::symlink_metadata(probe).is_err() {
            probe = probe.parent().unwrap_or(&self.root);
        }
        let resolved = fs::canonicalize(probe).map_err(|error| {
            Failure::new(
                Code::SaveFailed,
                format!("cannot resolve {}: {error}", probe.display()),
            )
        })?;
        if !resolved.starts_with(&self.root) {
            return Err(Failure::new(
                Code::SaveRejected,
                format!(
                    "{} resolves to {}, outside the project folder {}",
                    target.display(),
                    resolved.display(),
                    self.root.display()
                ),
            ));
        }
        Ok(resolved)
    }

    /// Streams a PNG from `source` into a new file named for the prompt. A partial file is
    /// removed when the stream or the disk fails. `network` converts a read error into the
    /// failure the caller reports.
    pub fn write_png(
        &self,
        prompt: &str,
        stamp: &str,
        source: &mut dyn Read,
        network: &dyn Fn(&std::io::Error) -> Failure,
    ) -> Result<Saved, Failure> {
        self.write_media(prompt, stamp, None, source, network)
    }

    /// Videos retain their recognized container extension. Dimensions are unknown (zero).
    pub fn write_media(
        &self,
        prompt: &str,
        stamp: &str,
        video_extension: Option<&str>,
        source: &mut dyn Read,
        network: &dyn Fn(&std::io::Error) -> Failure,
    ) -> Result<Saved, Failure> {
        if video_extension.is_some_and(|ext| {
            !matches!(
                ext,
                "webm" | "mp4" | "wav" | "flac" | "mp3" | "ogg" | "glb" | "gltf" | "obj" | "fbx"
            )
        }) {
            return Err(bad_image(
                "unrecognized media container; expected webm, mp4, wav, flac, mp3, ogg, glb, gltf, obj or fbx",
            ));
        }
        let mut head = [0u8; PNG_HEAD];
        source.read_exact(&mut head).map_err(|error| {
            if error.kind() == ErrorKind::UnexpectedEof {
                bad_image("the media is shorter than its header")
            } else {
                network(&error)
            }
        })?;
        let (width, height) = match video_extension {
            None => png_size(&head)?,
            Some("webm") if head[..4] == [0x1a, 0x45, 0xdf, 0xa3] => (0, 0),
            Some("mp4") if &head[4..8] == b"ftyp" => (0, 0),
            Some("wav") if &head[..4] == b"RIFF" => (0, 0),
            Some("flac") if &head[..4] == b"fLaC" => (0, 0),
            Some("ogg") if &head[..4] == b"OggS" => (0, 0),
            Some("mp3") if &head[..3] == b"ID3" || (head[0] == 0xff && head[1] & 0xe0 == 0xe0) => {
                (0, 0)
            }
            Some("glb") if &head[..4] == b"glTF" => (0, 0),
            Some("gltf" | "obj" | "fbx") => (0, 0),
            Some(_) => {
                return Err(bad_image(
                    "ComfyUI returned an invalid video container header",
                ));
            }
        };

        let dir = self.check_contained(true)?;
        let slug = slug(prompt);
        let (path, mut file) = create_unique(&dir, stamp, &slug, video_extension.unwrap_or("png"))?;
        let outcome = (|| {
            file.write_all(&head).map_err(|e| save_failed(&path, &e))?;
            let mut bytes = PNG_HEAD as u64;
            let mut buffer = vec![0u8; 64 * 1024];
            loop {
                let read = match source.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(read) => read,
                    Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                    Err(error) => return Err(network(&error)),
                };
                bytes += read as u64;
                if bytes > MAX_IMAGE_BYTES {
                    return Err(bad_image(&format!(
                        "the image is larger than {MAX_IMAGE_BYTES} bytes"
                    )));
                }
                file.write_all(&buffer[..read])
                    .map_err(|e| save_failed(&path, &e))?;
            }
            file.flush().map_err(|e| save_failed(&path, &e))?;
            Ok(bytes)
        })();
        match outcome {
            Ok(bytes) => Ok(Saved {
                path,
                bytes,
                width,
                height,
            }),
            Err(failure) => {
                drop(file);
                let _ = fs::remove_file(&path);
                Err(failure)
            }
        }
    }
}

fn create_unique(
    dir: &Path,
    stamp: &str,
    slug: &str,
    extension: &str,
) -> Result<(PathBuf, std::fs::File), Failure> {
    for attempt in 1..=MAX_SUFFIX {
        let path = dir.join(Path::new(&file_name(stamp, slug, attempt)).with_extension(extension));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(save_failed(&path, &error)),
        }
    }
    Err(Failure::new(
        Code::SaveFailed,
        format!(
            "every name for {stamp}-{slug} is taken in {}",
            dir.display()
        ),
    ))
}

fn save_failed(path: &Path, error: &std::io::Error) -> Failure {
    Failure::new(
        Code::SaveFailed,
        format!("cannot write {}: {error}", path.display()),
    )
}

fn bad_image(message: &str) -> Failure {
    Failure::new(Code::BadResponse, message)
}

/// Width and height from the PNG signature and the IHDR chunk that must open the file.
fn png_size(head: &[u8; PNG_HEAD]) -> Result<(u32, u32), Failure> {
    if head[..8] != PNG_SIGNATURE || &head[12..16] != b"IHDR" {
        return Err(bad_image("ComfyUI returned a file that is not a PNG image"));
    }
    let word = |at: usize| u32::from_be_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
    let (width, height) = (word(16), word(20));
    if width == 0 || height == 0 {
        return Err(bad_image("the PNG header declares an empty image"));
    }
    Ok((width, height))
}

/// A lowercase ASCII slug of at most [`SLUG_LEN`] characters; `image` when nothing is left.
pub fn slug(prompt: &str) -> String {
    let mut out = String::new();
    let mut pending_dash = false;
    for ch in prompt.chars() {
        if ch.is_ascii_alphanumeric() {
            if pending_dash && !out.is_empty() {
                out.push('-');
            }
            pending_dash = false;
            out.push(ch.to_ascii_lowercase());
        } else {
            pending_dash = true;
        }
        if out.len() >= SLUG_LEN {
            break;
        }
    }
    let out = out.trim_end_matches('-');
    if out.is_empty() {
        "image".to_owned()
    } else {
        out.to_owned()
    }
}

/// `YYYYMMDD-HHmmss-<slug>.png`, or `…-<slug>-2.png`, `-3`… for the following attempts.
pub fn file_name(stamp: &str, slug: &str, attempt: u32) -> String {
    if attempt <= 1 {
        format!("{stamp}-{slug}.png")
    } else {
        format!("{stamp}-{slug}-{attempt}.png")
    }
}

/// The local time as `YYYYMMDD-HHmmss`.
pub fn stamp_now() -> String {
    chrono::Local::now().format("%Y%m%d-%H%M%S").to_string()
}
