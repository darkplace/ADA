//! The Notes panel's files: Markdown and plain-text notes under the data directory, one folder per
//! scope (`panel-notes/<safe project id>/`, or `panel-notes/global/`), the legacy layout.
//!
//! Names are sanitized the way the legacy panel does it (unsafe characters become `_`, the
//! extension is `.md` or `.txt`), and a name that tries to leave the folder (a path separator, a
//! NUL byte, `.` or `..`) is refused rather than rewritten. A scope is only ever a single safe path
//! component. Notes are small text files: more than [`MAX_BYTES`] is refused on read and write, and
//! anything that is not a plain file (a symlink, a folder) is never read, written over or listed.
//!
//! Elevation: the root is the same `<dataDir>/panel-notes` from `AppData` (`%APPDATA%\ADA` on
//! Windows, resolved from the environment with no elevation-specific rewrite). Private folders and
//! note files get a protected DACL granting only the current user SID; an elevated split token
//! carries that same user SID, so an elevated ADA reads and writes them without `ACCESS IS DENIED`
//! and the privacy ACL is not widened (no Administrators ACE is added). The separate atomic
//! replacement behavior of `ConfinedDir::rename_replace` belongs to `windows-notes-access`.
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use serde::Serialize;

use crate::panel::PanelError;

/// The folder under the data directory.
pub const DIR: &str = "panel-notes";
/// The scope of notes that belong to no project.
pub const GLOBAL: &str = "global";
pub const MAX_BYTES: u64 = 1024 * 1024;
const MAX_NOTES: usize = 500;
const MAX_NAME_CHARS: usize = 80;

/// One note as the list shows it (the legacy `NoteFile`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteFile {
    pub name: String,
    /// Last write, epoch milliseconds.
    pub updated_at: i64,
    pub bytes: u64,
}

/// One safe folder name for a scope: characters outside `A-Za-z0-9._-` become `_`, at most 80, and
/// a name that is only dots (`.`, `..`) or empty cannot name a folder.
pub fn safe_scope(scope: &str) -> String {
    let id: String = scope
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .take(80)
        .collect();
    if id.is_empty() {
        "default".to_owned()
    } else if id.chars().all(|c| c == '.') {
        id.replace('.', "_")
    } else {
        id
    }
}

fn has_note_ext(name: &str) -> Option<&'static str> {
    let lower = name.to_lowercase();
    if lower.ends_with(".md") {
        Some("md")
    } else if lower.ends_with(".txt") {
        Some("txt")
    } else {
        None
    }
}

/// One note name, extension included. Markdown is the default extension.
pub fn note_name(input: &str) -> Result<String, PanelError> {
    let raw = input.trim();
    if raw.contains(['/', '\\', '\0']) || raw == "." || raw == ".." {
        return Err(PanelError::rejected(
            "a note name cannot contain a path or be . or ..",
        ));
    }
    let raw: String = raw
        .chars()
        .map(|c| {
            if matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let ext = has_note_ext(&raw);
    let stem = match ext {
        Some(_) => &raw[..raw.len() - ext.map_or(0, |e| e.len() + 1)],
        None => raw.as_str(),
    };
    let base: String = stem
        .trim_start_matches('.')
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '_' | ' ' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let base: String = base.trim().chars().take(MAX_NAME_CHARS).collect();
    let base = if base.is_empty() || base == "." || base == ".." {
        "note"
    } else {
        base.as_str()
    };
    Ok(format!("{base}.{}", ext.unwrap_or("md")))
}

fn scope_dir(root: &Path, scope: &str) -> PathBuf {
    root.join(safe_scope(scope))
}

fn millis(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

/// A note's file, only when it is a plain file (never a symlink or a folder).
fn plain_file(path: &Path) -> Result<Option<fs::Metadata>, PanelError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Ok(Some(meta)),
        Ok(_) => Err(PanelError::rejected("that note is not a plain file")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(PanelError::io("cannot inspect the note", error)),
    }
}

/// The scope's notes, newest first. A scope with no folder yet has no notes.
pub fn list(root: &Path, scope: &str) -> Result<Vec<NoteFile>, PanelError> {
    #[cfg(windows)]
    {
        return list_windows(root, scope);
    }
    #[cfg(not(windows))]
    {
        let dir = scope_dir(root, scope);
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(PanelError::io("cannot list the notes", error)),
        };
        let mut notes = Vec::new();
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if has_note_ext(&name).is_none() {
                continue;
            }
            // `symlink_metadata`: a symlink named `x.md` is not a note.
            let Ok(meta) = fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            notes.push(NoteFile {
                name,
                updated_at: millis(&meta),
                bytes: meta.len(),
            });
            if notes.len() >= MAX_NOTES {
                break;
            }
        }
        notes.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(notes)
    }
}

pub fn read(root: &Path, scope: &str, name: &str) -> Result<String, PanelError> {
    #[cfg(windows)]
    {
        return read_windows(root, scope, name);
    }
    #[cfg(not(windows))]
    {
        let path = scope_dir(root, scope).join(note_name(name)?);
        let meta =
            plain_file(&path)?.ok_or_else(|| PanelError::rejected("that note does not exist"))?;
        if meta.len() > MAX_BYTES {
            return Err(PanelError::rejected("that note is larger than 1 MiB"));
        }
        let mut bytes = Vec::new();
        fs::File::open(&path)
            .and_then(|file| file.take(MAX_BYTES + 1).read_to_end(&mut bytes))
            .map_err(|error| PanelError::io("cannot read the note", error))?;
        String::from_utf8(bytes).map_err(|_| PanelError::rejected("that note is not valid UTF-8 text"))
    }
}

/// Writes (or replaces) a note and returns it as the list shows it. The write goes through a
/// temporary file and a rename, so a crash never leaves half a note.
pub fn write(root: &Path, scope: &str, name: &str, content: &str) -> Result<NoteFile, PanelError> {
    #[cfg(windows)]
    {
        return write_windows(root, scope, name, content);
    }
    #[cfg(not(windows))]
    {
        if content.len() as u64 > MAX_BYTES {
            return Err(PanelError::rejected("a note cannot be larger than 1 MiB"));
        }
        let name = note_name(name)?;
        let dir = scope_dir(root, scope);
        fs::create_dir_all(&dir)
            .map_err(|error| PanelError::io("cannot create the notes folder", error))?;
        let path = dir.join(&name);
        plain_file(&path)?;
        let temp = dir.join(format!(".{name}.saving"));
        // `create_new` refuses a planted file or link at the temporary name.
        let _ = fs::remove_file(&temp);
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .and_then(|mut file| file.write_all(content.as_bytes()))
            .map_err(|error| PanelError::io("cannot write the note", error))?;
        if let Err(error) = fs::rename(&temp, &path) {
            let _ = fs::remove_file(&temp);
            return Err(PanelError::io("cannot save the note", error));
        }
        let meta = fs::symlink_metadata(&path)
            .map_err(|error| PanelError::io("cannot inspect the note", error))?;
        Ok(NoteFile {
            name,
            updated_at: millis(&meta),
            bytes: meta.len(),
        })
    }
}

/// Removes one note; removing a note that is already gone is not an error (the legacy `force`).
pub fn remove(root: &Path, scope: &str, name: &str) -> Result<(), PanelError> {
    #[cfg(windows)]
    {
        return remove_windows(root, scope, name);
    }
    #[cfg(not(windows))]
    {
        let path = scope_dir(root, scope).join(note_name(name)?);
        if plain_file(&path)?.is_some() {
            fs::remove_file(&path).map_err(|error| PanelError::io("cannot remove the note", error))?;
        }
        Ok(())
    }
}

#[cfg(windows)]
fn open_scope_existing(
    root: &Path,
    scope: &str,
) -> Result<Option<crate::platform::fs::ConfinedDir>, PanelError> {
    let dir = match crate::platform::fs::ConfinedDir::open(root) {
        Ok(dir) => dir,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(PanelError::io("cannot inspect the note", error)),
    };
    match dir.open_subdir(&safe_scope(scope)) {
        Ok(scope_dir) => Ok(Some(scope_dir)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(PanelError::io("cannot inspect the note", error)),
    }
}

#[cfg(windows)]
fn list_windows(root: &Path, scope: &str) -> Result<Vec<NoteFile>, PanelError> {
    let Some(scope_dir) = open_scope_existing(root, scope)? else {
        return Ok(Vec::new());
    };
    let names = scope_dir
        .list_dir(Path::new(""))
        .map_err(|error| PanelError::io("cannot list the notes", error))?;
    let mut notes = Vec::new();
    for name in names {
        if has_note_ext(&name).is_none() {
            continue;
        }
        let Ok(file) = scope_dir.open_read(Path::new(&name), false) else {
            continue;
        };
        let Ok(meta) = file.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        notes.push(NoteFile {
            name,
            updated_at: millis(&meta),
            bytes: meta.len(),
        });
        if notes.len() >= MAX_NOTES {
            break;
        }
    }
    notes.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(notes)
}

#[cfg(windows)]
fn read_windows(root: &Path, scope: &str, name: &str) -> Result<String, PanelError> {
    let name = note_name(name)?;
    let Some(scope_dir) = open_scope_existing(root, scope)? else {
        return Err(PanelError::rejected("that note does not exist"));
    };
    let file = match scope_dir.open_read(Path::new(&name), false) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(PanelError::rejected("that note does not exist"));
        }
        Err(_) => return Err(PanelError::rejected("that note is not a plain file")),
    };
    let meta = file
        .metadata()
        .map_err(|error| PanelError::io("cannot inspect the note", error))?;
    if meta.len() > MAX_BYTES {
        return Err(PanelError::rejected("that note is larger than 1 MiB"));
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| PanelError::io("cannot read the note", error))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(PanelError::rejected("that note is larger than 1 MiB"));
    }
    String::from_utf8(bytes).map_err(|_| PanelError::rejected("that note is not valid UTF-8 text"))
}

#[cfg(windows)]
fn write_windows(
    root: &Path,
    scope: &str,
    name: &str,
    content: &str,
) -> Result<NoteFile, PanelError> {
    if content.len() as u64 > MAX_BYTES {
        return Err(PanelError::rejected("a note cannot be larger than 1 MiB"));
    }
    let name = note_name(name)?;
    crate::platform::fs::create_dir_all_private(root)
        .map_err(|error| PanelError::io("cannot create the notes folder", error))?;
    let dir = crate::platform::fs::ConfinedDir::open(root)
        .map_err(|error| PanelError::io("cannot create the notes folder", error))?;
    let scope_dir = dir
        .ensure_subdir(&safe_scope(scope))
        .map_err(|error| PanelError::io("cannot create the notes folder", error))?;
    match scope_dir.open_read(Path::new(&name), false) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(PanelError::rejected("that note is not a plain file")),
    }
    let temp_name = format!(".{name}.saving");
    match scope_dir.unlink(&temp_name) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(PanelError::io("cannot write the note", error)),
    }
    let mut file = scope_dir
        .open_write(Path::new(&temp_name), true, true, 0o600)
        .map_err(|error| PanelError::io("cannot write the note", error))?;
    let write_result = (|| -> Result<fs::Metadata, PanelError> {
        file.write_all(content.as_bytes())
            .map_err(|error| PanelError::io("cannot write the note", error))?;
        file.metadata()
            .map_err(|error| PanelError::io("cannot inspect the note", error))
    })();
    drop(file);
    let meta = match write_result {
        Ok(meta) => meta,
        Err(error) => {
            let _ = scope_dir.unlink(&temp_name);
            return Err(error);
        }
    };
    if let Err(error) = scope_dir.rename_replace(&temp_name, &name) {
        let _ = scope_dir.unlink(&temp_name);
        return Err(PanelError::io("cannot save the note", error));
    }
    Ok(NoteFile {
        name,
        updated_at: millis(&meta),
        bytes: meta.len(),
    })
}

#[cfg(windows)]
fn remove_windows(root: &Path, scope: &str, name: &str) -> Result<(), PanelError> {
    let name = note_name(name)?;
    let Some(scope_dir) = open_scope_existing(root, scope)? else {
        return Ok(());
    };
    match scope_dir.open_read(Path::new(&name), false) {
        Ok(_) => {
            scope_dir
                .unlink(&name)
                .map_err(|error| PanelError::io("cannot remove the note", error))?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(PanelError::rejected("that note is not a plain file")),
    }
    Ok(())
}

