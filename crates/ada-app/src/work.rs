//! The Work panel's filesystem: one project folder, listed, previewed and edited.
//!
//! The views never send an absolute path. They name a project (the folder comes from the stored
//! project) and a path relative to that folder, with `/` separators. Every path is checked twice:
//! the text (no NUL, no absolute path, no `..`) and the real location after symlinks are resolved,
//! which must be inside the canonical project folder. A symlink that points outside is listed as
//! blocked and is never read, listed through or written through; renaming or removing it acts on
//! the link itself, never on its target. Nothing here opens an external program.
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use serde::Serialize;

use crate::panel::PanelError;

/// The largest file the preview reads.
pub const PREVIEW_MAX_BYTES: u64 = 256 * 1024;
/// The most entries one listing returns.
pub const MAX_ENTRIES: usize = 1000;
const MAX_NAME_BYTES: usize = 255;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    File,
    Directory,
    /// A link that cannot be followed: it points outside the folder, or nowhere.
    Symlink,
}

/// One entry of a listing (the legacy `WorkEntry`, with a path relative to the project folder).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub name: String,
    /// Relative to the project folder, `/` separated.
    pub path: String,
    pub kind: Kind,
    /// The entry is a symlink (to something inside the folder unless `blocked`).
    pub link: bool,
    pub blocked: bool,
    pub size: u64,
    pub modified_at: i64,
    pub hidden: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listing {
    pub path: String,
    pub entries: Vec<Entry>,
    /// The folder had more entries than a listing returns.
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub path: String,
    pub name: String,
    pub size: u64,
    pub text: String,
}

/// A canonical project folder every other path is checked against.
pub struct Root {
    real: PathBuf,
}

fn inside(root: &Path, target: &Path) -> bool {
    target.starts_with(root)
}

/// The components of a relative path from the views. `""` and `.` are the folder itself; repeated
/// separators and `./` segments normalize away, while absolute paths (POSIX or Windows), `..`
/// and NUL bytes are refused.
fn components(relative: &str) -> Result<Vec<&str>, PanelError> {
    if relative.contains('\0') {
        return Err(PanelError::rejected("the path contains a NUL byte"));
    }
    let bytes = relative.as_bytes();
    let windows_drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if relative.starts_with('/')
        || relative.starts_with('\\')
        || Path::new(relative).has_root()
        || windows_drive
    {
        return Err(PanelError::rejected(
            "the path must be relative to the project folder",
        ));
    }
    let mut parts = Vec::new();
    for part in relative.split(|ch| ch == '/' || ch == '\\') {
        match part {
            "" | "." => {}
            ".." => return Err(PanelError::rejected("the path leaves the project folder")),
            other => parts.push(other),
        }
    }
    Ok(parts)
}

/// A single new name: no separator, not `.` or `..`, not empty, at most 255 bytes.
fn safe_name(name: &str) -> Result<&str, PanelError> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains(['/', '\\', '\0'])
        || trimmed.len() > MAX_NAME_BYTES
    {
        return Err(PanelError::rejected("that is not a valid file name"));
    }
    Ok(trimmed)
}

fn millis(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

fn join_rel(parent: &str, name: &str) -> String {
    let parent = parent.trim_matches('/');
    if parent.is_empty() || parent == "." {
        name.to_owned()
    } else {
        format!("{parent}/{name}")
    }
}

/// `a/b/c` is `("a/b", "c")`; a path with no parent has `""`.
fn split_last(relative: &str) -> Result<(String, String), PanelError> {
    let mut parts = components(relative)?;
    let name = parts
        .pop()
        .ok_or_else(|| PanelError::rejected("the project folder itself cannot be changed"))?;
    Ok((parts.join("/"), name.to_owned()))
}

impl Root {
    /// The project folder, which must exist and be a directory.
    pub fn open(folder: &Path) -> Result<Self, PanelError> {
        if folder.as_os_str().is_empty() {
            return Err(PanelError::rejected("this project has no folder"));
        }
        let real = fs::canonicalize(folder).map_err(|error| {
            PanelError::io(
                format!("cannot open the project folder {}", folder.display()),
                error,
            )
        })?;
        if !real.is_dir() {
            return Err(PanelError::rejected("the project folder is not a folder"));
        }
        Ok(Self { real })
    }

    /// The real location of an existing path, which must be inside the project folder once every
    /// symlink on the way is resolved. The error names the canonical relative path, never a
    /// doubled prefix or a stale separator.
    fn resolve(&self, relative: &str) -> Result<PathBuf, PanelError> {
        let parts = components(relative)?;
        let normalized = parts.join("/");
        let mut path = self.real.clone();
        for part in &parts {
            path.push(part);
        }
        let real = fs::canonicalize(&path)
            .map_err(|error| PanelError::io(format!("cannot open {normalized:?}"), error))?;
        if !inside(&self.real, &real) {
            return Err(PanelError::rejected("the path leaves the project folder"));
        }
        Ok(real)
    }

    /// Resolves a project-relative path for native open/reveal actions, keeping the same
    /// containment and symlink checks as the Work panel.
    pub(crate) fn resolve_path(&self, relative: &str) -> Result<PathBuf, PanelError> {
        self.resolve(relative)
    }

    /// The parent folder of an entry (resolved), and the entry's own path inside it. The entry is
    /// not resolved, so a symlink is the link, not its target.
    fn entry(&self, relative: &str) -> Result<(PathBuf, PathBuf), PanelError> {
        let (parent, name) = split_last(relative)?;
        let parent = self.resolve(&parent)?;
        let path = parent.join(&name);
        Ok((parent, path))
    }

    pub fn list(&self, relative: &str) -> Result<Listing, PanelError> {
        let dir = self.resolve(relative)?;
        if !dir.is_dir() {
            return Err(PanelError::rejected("that is not a folder"));
        }
        let shown = components(relative)?.join("/");
        let reader =
            fs::read_dir(&dir).map_err(|error| PanelError::io("cannot list the folder", error))?;
        let mut entries = Vec::new();
        let mut truncated = false;
        for item in reader.flatten() {
            if entries.len() >= MAX_ENTRIES {
                truncated = true;
                break;
            }
            let Some(name) = item.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let Ok(meta) = fs::symlink_metadata(item.path()) else {
                continue;
            };
            let link = meta.file_type().is_symlink();
            let (kind, blocked, size, modified) = if link {
                // Follow the link only to say what it is, and only when it stays inside.
                match fs::canonicalize(item.path()) {
                    Ok(target) if inside(&self.real, &target) => match fs::metadata(&target) {
                        Ok(info) if info.is_dir() => (Kind::Directory, false, 0, millis(&info)),
                        Ok(info) => (Kind::File, false, info.len(), millis(&info)),
                        Err(_) => (Kind::Symlink, true, 0, millis(&meta)),
                    },
                    _ => (Kind::Symlink, true, 0, millis(&meta)),
                }
            } else if meta.is_dir() {
                (Kind::Directory, false, 0, millis(&meta))
            } else {
                (Kind::File, false, meta.len(), millis(&meta))
            };
            entries.push(Entry {
                hidden: name.starts_with('.'),
                path: join_rel(&shown, &name),
                name,
                kind,
                link,
                blocked,
                size,
                modified_at: modified,
            });
        }
        entries.sort_by(|a, b| {
            let folder = |e: &Entry| e.kind == Kind::Directory;
            folder(b)
                .cmp(&folder(a))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(Listing {
            path: shown,
            entries,
            truncated,
        })
    }

    /// A text file's content, for the preview. A file over 256 KiB, one with a NUL byte and one
    /// that is not UTF-8 text are refused.
    pub fn read(&self, relative: &str) -> Result<Preview, PanelError> {
        let path = self.resolve(relative)?;
        let meta =
            fs::metadata(&path).map_err(|error| PanelError::io("cannot read the file", error))?;
        if !meta.is_file() {
            return Err(PanelError::rejected("that is not a file"));
        }
        if meta.len() > PREVIEW_MAX_BYTES {
            return Err(PanelError::rejected(format!(
                "the file is larger than the {} KiB preview limit",
                PREVIEW_MAX_BYTES / 1024
            )));
        }
        let mut bytes = Vec::new();
        fs::File::open(&path)
            .and_then(|file| file.take(PREVIEW_MAX_BYTES + 1).read_to_end(&mut bytes))
            .map_err(|error| PanelError::io("cannot read the file", error))?;
        if bytes.len() as u64 > PREVIEW_MAX_BYTES {
            return Err(PanelError::rejected(
                "the file is larger than the preview limit",
            ));
        }
        if bytes.contains(&0) {
            return Err(PanelError::rejected(
                "the file looks binary, so it has no text preview",
            ));
        }
        let text = String::from_utf8(bytes).map_err(|_| {
            PanelError::rejected("the file is not UTF-8 text, so it has no preview")
        })?;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_owned();
        Ok(Preview {
            path: components(relative)?.join("/"),
            name,
            size: meta.len(),
            text,
        })
    }

    pub fn create_folder(&self, parent: &str, name: &str) -> Result<(), PanelError> {
        let parent = self.resolve(parent)?;
        if !parent.is_dir() {
            return Err(PanelError::rejected("that is not a folder"));
        }
        let target = parent.join(safe_name(name)?);
        if fs::symlink_metadata(&target).is_ok() {
            return Err(PanelError::rejected(
                "something with that name already exists",
            ));
        }
        fs::create_dir(&target).map_err(|error| PanelError::io("cannot create the folder", error))
    }

    /// Renames an entry inside its folder. It never overwrites, and never moves between folders.
    pub fn rename(&self, relative: &str, name: &str) -> Result<(), PanelError> {
        let (parent, path) = self.entry(relative)?;
        if fs::symlink_metadata(&path).is_err() {
            return Err(PanelError::rejected("that entry does not exist"));
        }
        let target = parent.join(safe_name(name)?);
        if fs::symlink_metadata(&target).is_ok() {
            return Err(PanelError::rejected(
                "something with that name already exists",
            ));
        }
        fs::rename(&path, &target).map_err(|error| PanelError::io("cannot rename", error))
    }

    /// Removes a file, a link (never its target) or a folder with everything in it. It refuses
    /// unless the request says it was confirmed, and never touches the project folder itself.
    pub(crate) fn validate_remove(&self, relative: &str) -> Result<(), PanelError> {
        let (_, path) = self.entry(relative)?;
        fs::symlink_metadata(path).map_err(|e| PanelError::io("cannot remove", e))?;
        Ok(())
    }

    pub fn remove(&self, relative: &str, confirmed: bool) -> Result<(), PanelError> {
        if !confirmed {
            return Err(PanelError::rejected(
                "removing needs an explicit confirmation",
            ));
        }
        let (_, path) = self.entry(relative)?;
        let meta =
            fs::symlink_metadata(&path).map_err(|error| PanelError::io("cannot remove", error))?;
        let removed = if meta.is_dir() {
            fs::remove_dir_all(&path)
        } else {
            fs::remove_file(&path)
        };
        removed.map_err(|error| PanelError::io("cannot remove", error))
    }
}

