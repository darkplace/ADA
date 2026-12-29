//! Cross-platform filesystem helpers: private permissions, symlink-safe opens, locking, and
//! confined directory operations.
//!
//! `write_atomic`, `write_atomic_private` and `read_file_capped` are ported/adapted from
//! `storytold/craft-anything` `crates/platform/src/fs.rs` (and `craft-libs` atomic writes),
//! licensed MIT OR Apache-2.0. Copyright Craft Anything contributors. Adapted for ADA to
//! return `std::io::Result` and keep every operation free of `unsafe`.

use std::borrow::Cow;
use std::ffi::OsStr;
use std::fs::{File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Validates a single confined path component on Windows: non-empty, not `.`/`..`, no separators,
/// drive/stream colon, wildcard or control characters, no trailing dot/space and not a reserved
/// DOS device name.
#[cfg(windows)]
pub(crate) fn valid_component(name: &str) -> bool {
    if name.is_empty() || name == "." || name == ".." {
        return false;
    }
    if name.encode_utf16().count() > 255 {
        return false;
    }
    if name.chars().any(|c| {
        matches!(c, '/' | '\\' | ':' | '\0' | '<' | '>' | '"' | '|' | '?' | '*') || c.is_control()
    }) {
        return false;
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end()
        .to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && matches!(stem.as_bytes()[3], b'1'..=b'9'));
    !reserved
}

/// Windows-only private modes are those without group/other bits (`0o600`, `0o700`).
#[cfg(windows)]
fn is_private_mode(mode: u32) -> bool {
    (mode & 0o077) == 0 && (mode & 0o777) != 0
}

/// Rejects DOS device namespaces (`\\.\...`) and reserved device components before any path-based
/// Win32 open, so a pipe or device path is never opened blocking.
#[cfg(windows)]
pub(crate) fn is_special_path_str(text: &str) -> bool {
    let trimmed = text.trim_end_matches(['\\', '/']);
    if trimmed.starts_with(r"\\.\") || trimmed.starts_with(r"//./") {
        return true;
    }
    for component in text.split(['\\', '/']) {
        if component.is_empty() {
            continue;
        }
        let before_stream = component.split(':').next().unwrap_or(component);
        let some = before_stream.split('.').next().unwrap_or(before_stream);
        let stem = some.trim_end().to_ascii_uppercase();
        let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (stem.len() == 4
                && (stem.starts_with("COM") || stem.starts_with("LPT"))
                && matches!(stem.as_bytes()[3], b'1'..=b'9'));
        if reserved {
            return true;
        }
    }
    false
}

#[cfg(windows)]
fn is_special_path(path: &Path) -> bool {
    is_special_path_str(&path.to_string_lossy())
}

/// Classification of a reparse point observed on an open handle. Name surrogates (symlinks,
/// junctions/mount points), app execution aliases and unknown/third-party tags are rejected; a
/// Microsoft data reparse tag (for example a cloud placeholder) is accepted only on a regular leaf.
#[cfg(windows)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReparseClass {
    NotReparse,
    DataReparse,
    RejectReparse,
}

#[cfg(windows)]
pub(crate) fn classify_reparse(attributes: u32, tag: u32) -> ReparseClass {
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    const IO_REPARSE_TAG_NAME_SURROGATE: u32 = 0x2000_0000;
    const IO_REPARSE_TAG_MICROSOFT: u32 = 0x8000_0000;
    const IO_REPARSE_TAG_APPEXECLINK: u32 = 0x8000_001B;
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
        return ReparseClass::NotReparse;
    }
    if tag == 0
        || tag & IO_REPARSE_TAG_NAME_SURROGATE != 0
        || tag == IO_REPARSE_TAG_APPEXECLINK
        || tag & IO_REPARSE_TAG_MICROSOFT == 0
    {
        return ReparseClass::RejectReparse;
    }
    ReparseClass::DataReparse
}

/// `true` when an NTSTATUS from `FileRenameInformationEx` (class 65) means the OS or filesystem
/// rejected the class/flags and the anchored classic fallback is allowed; other codes are errors.
#[cfg(windows)]
pub(crate) fn rename_ex_unsupported_status(status: i32) -> bool {
    const STATUS_INVALID_INFO_CLASS: i32 = 0xC000_0003u32 as i32;
    const STATUS_NOT_SUPPORTED: i32 = 0xC000_00BBu32 as i32;
    const STATUS_INVALID_PARAMETER: i32 = 0xC000_000Du32 as i32;
    status == STATUS_INVALID_INFO_CLASS
        || status == STATUS_NOT_SUPPORTED
        || status == STATUS_INVALID_PARAMETER
}

/// Compares two Windows final paths case-insensitively by component and returns `true` only when
/// `target` is strictly beneath `root`.
#[cfg(windows)]
pub(crate) fn path_strictly_within(root: &str, target: &str) -> bool {
    fn components(text: &str) -> Vec<String> {
        let mut text = text;
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\").or_else(|| text.strip_prefix(r"//?/UNC/")) {
            text = rest;
        } else if let Some(rest) = text.strip_prefix(r"\\?\").or_else(|| text.strip_prefix(r"//?/")) {
            text = rest;
        }
        text.split(['\\', '/'])
            .filter(|part| !part.is_empty() && *part != ".")
            .map(|part| part.to_ascii_lowercase())
            .collect()
    }
    let root = components(root);
    let target = components(target);
    root.len() < target.len() && target[..root.len()] == root[..]
}

#[cfg(windows)]
mod windows_checks {
    use super::*;

    pub(super) fn traversal_denied() -> io::Error {
        super::super::winapi::traversal_error()
    }

    pub(super) fn verify_regular_nofollow(file: &File) -> io::Result<()> {
        let tag = super::super::winapi::attr_tag(file)?;
        if tag.attributes & 0x400 != 0 {
            match classify_reparse(tag.attributes, tag.reparse_tag) {
                ReparseClass::RejectReparse => return Err(traversal_denied()),
                ReparseClass::DataReparse => {
                    if tag.attributes & 0x10 != 0 {
                        return Err(traversal_denied());
                    }
                }
                ReparseClass::NotReparse => {}
            }
        }
        let kind = super::super::winapi::file_type(file)?;
        if kind != 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the path is not a regular file",
            ));
        }
        if tag.attributes & 0x10 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the path is a directory, not a file",
            ));
        }
        Ok(())
    }

    pub(super) fn verify_regular_no_reparse_at_all(file: &File) -> io::Result<()> {
        let tag = super::super::winapi::attr_tag(file)?;
        if tag.attributes & 0x400 != 0 {
            return Err(traversal_denied());
        }
        if tag.attributes & 0x10 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the path is a directory, not a file",
            ));
        }
        let kind = super::super::winapi::file_type(file)?;
        if kind != 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the path is not a regular file",
            ));
        }
        Ok(())
    }

    pub(super) fn verify_dir_no_reparse(file: &File) -> io::Result<()> {
        let tag = super::super::winapi::attr_tag(file)?;
        if tag.attributes & 0x400 != 0 {
            return Err(traversal_denied());
        }
        if tag.attributes & 0x10 == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the path is not a directory",
            ));
        }
        Ok(())
    }

    pub(super) fn open_root_verified(root: &Path) -> io::Result<File> {
        open_dir_anchored(root)
    }

    fn absolute_path(path: &Path) -> io::Result<PathBuf> {
        if path.is_absolute() {
            Ok(path.to_path_buf())
        } else {
            Ok(std::env::current_dir()?.join(path))
        }
    }

    fn split_absolute(path: &Path) -> io::Result<(PathBuf, Vec<String>)> {
        let path = absolute_path(path)?;
        let mut components = path.components();
        let root = match components.next() {
            Some(Component::Prefix(prefix)) => {
                let text = prefix.as_os_str().to_string_lossy();
                let mut root = text.into_owned();
                if !root.ends_with('\\') && !root.ends_with('/') {
                    root.push('\\');
                }
                PathBuf::from(root)
            }
            Some(Component::RootDir) => PathBuf::from("\\"),
            Some(Component::Normal(part)) => {
                let text = part.to_str().ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "non-UTF-8 path component")
                })?;
                if !valid_component(text) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "invalid path component",
                    ));
                }
                let mut cwd_split = split_absolute(&std::env::current_dir()?)?;
                cwd_split.1.push(text.to_owned());
                return Ok(cwd_split);
            }
            Some(Component::ParentDir) => return Err(traversal_denied()),
            Some(Component::CurDir) | None => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "path is empty",
                ));
            }
        };
        let mut names = Vec::new();
        for component in components {
            match component {
                Component::RootDir => {}
                Component::CurDir => {}
                Component::Normal(part) => {
                    let text = part.to_str().ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidInput, "non-UTF-8 path component")
                    })?;
                    if !valid_component(text) {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidInput,
                            "invalid path component",
                        ));
                    }
                    names.push(text.to_owned());
                }
                Component::ParentDir => return Err(traversal_denied()),
                Component::Prefix(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "unexpected path prefix",
                    ));
                }
            }
        }
        Ok((root, names))
    }

    pub(super) fn open_dir_anchored(path: &Path) -> io::Result<File> {
        let (root_path, names) = split_absolute(path)?;
        let root = super::super::winapi::open_root_dir(&root_path)?;
        verify_dir_no_reparse(&root)?;
        if names.is_empty() {
            return Ok(root);
        }
        let (dirs, last) = names.split_at(names.len() - 1);
        let parent = walk_dirs(root, dirs)?;
        let dir = super::super::winapi::open_child_dir(&parent, &last[0], false)?;
        verify_dir_no_reparse(&dir)?;
        Ok(dir)
    }

    /// Resolves an absolute (or cwd-relative) path through anchored component opens and returns
    /// the verified parent directory handle plus the final component name.
    pub(super) fn path_parent(path: &Path) -> io::Result<(File, String)> {
        let (root_path, names) = split_absolute(path)?;
        if names.is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "No filename"));
        }
        let root = super::super::winapi::open_root_dir(&root_path)?;
        verify_dir_no_reparse(&root)?;
        let (dirs, last) = names.split_at(names.len() - 1);
        let parent = walk_dirs(root, dirs)?;
        Ok((parent, last[0].clone()))
    }

    pub(super) fn create_dir_path_private(path: &Path) -> io::Result<()> {
        let (parent, name) = path_parent(path)?;
        let dir = super::super::winapi::create_child_dir(&parent, &name, true)?;
        if let Err(error) = verify_dir_no_reparse(&dir) {
            let _ = super::super::winapi::mark_delete_on_close(&dir);
            return Err(error);
        }
        Ok(())
    }

    /// Creates any missing directory components beneath an anchored root and returns the handle of
    /// the final directory. Existing components are verified against reparse points before being
    /// traversed; newly created components are private when `private_new` is set.
    pub(super) fn ensure_dir_all_anchored(path: &Path, private_new: bool) -> io::Result<File> {
        let (root_path, names) = split_absolute(path)?;
        let root = super::super::winapi::open_root_dir(&root_path)?;
        verify_dir_no_reparse(&root)?;
        let mut current = root;
        for name in names {
            match super::super::winapi::open_child_dir(&current, &name, false) {
                Ok(next) => {
                    verify_dir_no_reparse(&next)?;
                    current = next;
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    match super::super::winapi::create_child_dir(&current, &name, private_new) {
                        Ok(next) => {
                            if let Err(error) = verify_dir_no_reparse(&next) {
                                let _ = super::super::winapi::mark_delete_on_close(&next);
                                return Err(error);
                            }
                            current = next;
                        }
                        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                            let next = super::super::winapi::open_child_dir(
                                &current, &name, false,
                            )?;
                            verify_dir_no_reparse(&next)?;
                            current = next;
                        }
                        Err(error) => return Err(error),
                    }
                }
                Err(error) => return Err(error),
            }
        }
        Ok(current)
    }

    pub(super) fn set_path_private_dacl_anchored(
        path: &Path,
        expected: Option<super::super::winapi::PrivateKind>,
    ) -> io::Result<()> {
        use super::super::winapi::PrivateKind;
        let expect_dir = match expected {
            Some(PrivateKind::Dir) => Some(true),
            Some(PrivateKind::File) => Some(false),
            None => None,
        };
        // A directory or file may be the target; try the anchored parent and the expected kind.
        let (parent, name) = path_parent(path)?;
        let mut last_err = None;
        for is_dir in [true, false] {
            if let Some(want) = expect_dir
                && want != is_dir
            {
                continue;
            }
            match super::super::winapi::open_child_for_security(&parent, &name, is_dir) {
                Ok(file) => {
                    let tag = super::super::winapi::attr_tag(&file)?;
                    if tag.attributes & 0x400 != 0 {
                        return Err(traversal_denied());
                    }
                    if is_dir != (tag.attributes & 0x10 != 0) {
                        last_err = Some(io::Error::new(
                            io::ErrorKind::InvalidInput,
                            "path type does not match the expected kind",
                        ));
                        continue;
                    }
                    let kind = if is_dir {
                        PrivateKind::Dir
                    } else {
                        PrivateKind::File
                    };
                    return super::super::winapi::set_handle_private_dacl(&file, kind);
                }
                Err(error) => last_err = Some(error),
            }
        }
        Err(last_err.unwrap_or_else(|| io::Error::new(io::ErrorKind::NotFound, "path not found")))
    }

    pub(super) fn components(relative: &Path, allow_empty: bool) -> io::Result<Vec<String>> {
        let mut names = Vec::new();
        for component in relative.components() {
            match component {
                Component::CurDir => {}
                Component::Normal(part) => {
                    let text = part.to_str().ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidInput, "non-UTF-8 path component")
                    })?;
                    if !valid_component(text) {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidInput,
                            "invalid path component",
                        ));
                    }
                    names.push(text.to_owned());
                }
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(traversal_denied());
                }
            }
        }
        if names.is_empty() && !allow_empty {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "empty path"));
        }
        Ok(names)
    }

    pub(super) fn walk_dirs(parent: File, dirs: &[String]) -> io::Result<File> {
        let mut current = parent;
        for name in dirs {
            let next = super::super::winapi::open_child_dir(&current, name, false)?;
            verify_dir_no_reparse(&next)?;
            current = next;
        }
        Ok(current)
    }
}

/// Reads up to `max` bytes of a regular file, rejecting a file whose metadata already exceeds it.
pub fn read_file_capped(path: &Path, max: u64) -> io::Result<Vec<u8>> {
    #[cfg(windows)]
    {
        let file = open_nofollow(path, false)?;
        let (_attributes, size) = super::winapi::file_information(&file)?;
        if size > max {
            return Err(io::Error::other(format!(
                "{} is {} bytes; the limit is {max}",
                path.display(),
                size
            )));
        }
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(usize::try_from(size.min(max)).unwrap_or(0))
            .map_err(|_| io::Error::other("cannot reserve read buffer"))?;
        file.take(max.saturating_add(1)).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > max {
            return Err(io::Error::other(format!(
                "{} exceeds the {max} byte limit",
                path.display()
            )));
        }
        Ok(bytes)
    }
    #[cfg(not(windows))]
    {
        let meta = std::fs::metadata(path)?;
        if !meta.is_file() {
            return Err(io::Error::other(format!(
                "{} is not a regular file",
                path.display()
            )));
        }
        if meta.len() > max {
            return Err(io::Error::other(format!(
                "{} is {} bytes; the limit is {max}",
                path.display(),
                meta.len()
            )));
        }
        let file = open_nofollow(path, false)?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(usize::try_from(meta.len().min(max)).unwrap_or(0))
            .map_err(|_| io::Error::other("cannot reserve read buffer"))?;
        file.take(max.saturating_add(1)).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > max {
            return Err(io::Error::other(format!(
                "{} exceeds the {max} byte limit",
                path.display()
            )));
        }
        Ok(bytes)
    }
}

/// Writes `bytes` atomically (sibling temporary file, fsync, rename) keeping the existing
/// file's permissions when it exists, and creating parent folders if needed. On Windows the
/// temporary always carries a private DACL, so the final file is owner-only regardless of
/// `private`; that flag only changes POSIX permission bits on Unix.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic_impl(path, bytes, false)
}

/// Writes `bytes` atomically with owner-only permissions (`0o600` on Unix).
pub fn write_atomic_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic_impl(path, bytes, true)
}

#[cfg(not(windows))]
fn write_atomic_impl(path: &Path, bytes: &[u8], private: bool) -> io::Result<()> {
    let dir = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        Some(_) => PathBuf::from("."),
        None => {
            return Err(io::Error::other(format!(
                "{} has no parent folder",
                path.display()
            )));
        }
    };
    std::fs::create_dir_all(&dir)?;
    let existing_permissions = std::fs::metadata(path).ok().map(|meta| meta.permissions());
    let (temp, mut file) = create_temp_atomic(&dir, path, private)?;
    let result = (|| {
        if private {
            set_file_mode(&temp, 0o600)?;
        } else if let Some(permissions) = existing_permissions {
            std::fs::set_permissions(&temp, permissions)?;
        }
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        rename_retrying(&temp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

#[cfg(windows)]
fn write_atomic_impl(path: &Path, bytes: &[u8], private: bool) -> io::Result<()> {
    let dir = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        Some(_) => PathBuf::from("."),
        None => {
            return Err(io::Error::other(format!(
                "{} has no parent folder",
                path.display()
            )));
        }
    };
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| io::Error::other("No filename"))?;
    if !valid_component(name) || is_special_path(path) {
        return Err(windows_checks::traversal_denied());
    }
    let parent = windows_checks::ensure_dir_all_anchored(&dir, false)?;
    let existing = match super::winapi::open_child_any_read(&parent, name, false, false) {
        Ok(file) => {
            windows_checks::verify_regular_no_reparse_at_all(&file)?;
            Some(file)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    // Windows temporary files always carry the private DACL from creation; the `private` flag
    // only changes POSIX permission bits on Unix.
    let _ = private;
    let (_temp_name, mut file) = create_temp_atomic_in(&parent, Some(name), true)?;
    let write_result = file
        .write_all(bytes)
        .and_then(|()| super::winapi::flush_file(&file));
    let result = match write_result {
        Ok(()) => rename_replace_retrying(&file, &parent, name, existing),
        Err(error) => {
            drop(existing);
            RenameReplaceOutcome::NotRenamed(error)
        }
    };
    if !result.is_renamed() {
        let _ = super::winapi::mark_delete_on_close(&file);
    }
    drop(file);
    result.into_result()
}

#[cfg(windows)]
fn create_temp_atomic_in(
    parent: &File,
    destination_name: Option<&str>,
    private: bool,
) -> io::Result<(String, File)> {
    for _ in 0..64 {
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let name = format!(".ada.tmp-{}-{counter}", std::process::id());
        if destination_name.is_some_and(|destination| {
            destination
                .trim_end_matches(['.', ' '])
                .eq_ignore_ascii_case(&name)
        }) {
            continue;
        }
        match super::winapi::create_child_temp(parent, &name, private) {
            Ok(file) => return Ok((name, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not reserve an unused temporary file",
    ))
}

#[cfg(not(windows))]
fn create_temp_atomic(
    dir: &Path,
    destination: &Path,
    private: bool,
) -> io::Result<(PathBuf, File)> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        if private {
            options.mode(0o600);
        }
    }
    #[cfg(not(unix))]
    let _ = private;
    let destination_name = destination.file_name().and_then(|name| name.to_str());
    for _ in 0..64 {
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let name = format!(".ada.tmp-{}-{counter}", std::process::id());
        if destination_name.is_some_and(|destination| {
            destination
                .trim_end_matches(['.', ' '])
                .eq_ignore_ascii_case(&name)
        }) {
            continue;
        }
        let temp = dir.join(name);
        match options.open(&temp) {
            Ok(file) => return Ok((temp, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not reserve an unused temporary file",
    ))
}

#[cfg(windows)]
fn create_temp_atomic(
    dir: &Path,
    destination: &Path,
    private: bool,
) -> io::Result<(PathBuf, File)> {
    let parent = windows_checks::open_root_verified(dir)?;
    let destination_name = destination.file_name().and_then(|name| name.to_str());
    let (name, file) = create_temp_atomic_in(&parent, destination_name, private)?;
    Ok((dir.join(name), file))
}

/// On Windows another program may briefly hold the destination open; retry before giving up.
#[cfg(not(windows))]
fn rename_retrying(from: &Path, to: &Path) -> io::Result<()> {
    let mut tries = 0;
    loop {
        match std::fs::rename(from, to) {
            Err(error)
                if error.kind() == io::ErrorKind::PermissionDenied && tries < 20 =>
            {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            result => return result,
        }
    }
}

#[cfg(windows)]
fn rename_retrying(
    handle: &File,
    parent: &File,
    new_name: &str,
    replace: bool,
) -> io::Result<()> {
    let mut tries = 0;
    loop {
        match super::winapi::rename_handle(handle, parent, new_name, replace) {
            Err(error) if is_rename_retryable(&error) && tries < 20 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            result => return result,
        }
    }
}

#[cfg(windows)]
fn is_rename_retryable(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied
        || matches!(error.raw_os_error(), Some(5) | Some(32) | Some(33))
}

#[cfg(windows)]
enum RenameExAttempt {
    Unsupported,
    Failed(io::Error),
}

#[cfg(windows)]
fn rename_ex_retrying(
    source: &File,
    parent: &File,
    new_name: &str,
) -> Result<(), RenameExAttempt> {
    let mut tries = 0;
    loop {
        match super::winapi::rename_handle_replace(source, parent, new_name) {
            Ok(()) => return Ok(()),
            Err(super::winapi::RenameExError::Unsupported) => {
                return Err(RenameExAttempt::Unsupported);
            }
            Err(super::winapi::RenameExError::Failed(error))
                if is_rename_retryable(&error) && tries < 20 =>
            {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(super::winapi::RenameExError::Failed(error)) => {
                return Err(RenameExAttempt::Failed(error));
            }
        }
    }
}

/// Outcome of a replace attempt, distinguishing whether the destination name now points at the
/// renamed source. Callers must delete the temporary handle on error only when this is
/// `NotRenamed`; a post-check failure after a successful rename must not erase the saved file.
#[cfg(windows)]
enum RenameReplaceOutcome {
    Renamed,
    RenamedButPostCheckFailed(io::Error),
    NotRenamed(io::Error),
}

#[cfg(windows)]
impl RenameReplaceOutcome {
    fn is_renamed(&self) -> bool {
        !matches!(self, RenameReplaceOutcome::NotRenamed(_))
    }

    fn into_result(self) -> io::Result<()> {
        match self {
            RenameReplaceOutcome::Renamed => Ok(()),
            RenameReplaceOutcome::RenamedButPostCheckFailed(error)
            | RenameReplaceOutcome::NotRenamed(error) => Err(error),
        }
    }
}






#[cfg(windows)]
fn post_rename_verify(source: &File) -> io::Result<()> {
    windows_checks::verify_regular_no_reparse_at_all(source)
}

/// Replaces `new_name` beneath `parent` with `source`. When a verified destination handle exists,
/// first tries `FileRenameInformationEx` with POSIX semantics while that handle stays open; if the
/// OS/filesystem rejects the class/flags, closes the handle and revalidates the destination
/// (regular, no reparse) before the anchored classic `ReplaceIfExists` rename, then verifies the
/// renamed source handle itself. The outcome records whether the rename took effect so callers
/// never delete the saved destination after a post-rename validation failure.
#[cfg(windows)]
fn rename_replace_retrying(
    source: &File,
    parent: &File,
    new_name: &str,
    target: Option<File>,
) -> RenameReplaceOutcome {
    let Some(target_handle) = target else {
        return match rename_retrying(source, parent, new_name, false) {
            Ok(()) => RenameReplaceOutcome::Renamed,
            Err(error) => RenameReplaceOutcome::NotRenamed(error),
        };
    };
    match rename_ex_retrying(source, parent, new_name) {
        Ok(()) => {
            drop(target_handle);
            RenameReplaceOutcome::Renamed
        }
        Err(RenameExAttempt::Failed(error)) => {
            drop(target_handle);
            RenameReplaceOutcome::NotRenamed(error)
        }
        Err(RenameExAttempt::Unsupported) => {
            drop(target_handle);
            let before = match super::winapi::open_child_any_read(parent, new_name, false, false) {
                Ok(file) => file,
                Err(error) => return RenameReplaceOutcome::NotRenamed(error),
            };
            if let Err(error) = windows_checks::verify_regular_no_reparse_at_all(&before) {
                return RenameReplaceOutcome::NotRenamed(error);
            }
            drop(before);
            if let Err(error) = rename_retrying(source, parent, new_name, true) {
                return RenameReplaceOutcome::NotRenamed(error);
            }
            match post_rename_verify(source) {
                Ok(()) => RenameReplaceOutcome::Renamed,
                Err(error) => RenameReplaceOutcome::RenamedButPostCheckFailed(error),
            }
        }
    }
}

/// Restricts an existing file to owner read/write (`0o600` on Unix; private DACL on Windows).
///
/// On Windows the private DACL is a protected single ACE for the current user SID, which is also
/// present in an elevated split token: running ADA elevated keeps owner-only privacy without
/// adding an Administrators ACE and without denying the app access to its own data. The path is
/// never rewritten for elevation (same `%APPDATA%\ADA` for a same-user UAC token).
pub fn set_private_file_mode(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        windows_checks::set_path_private_dacl_anchored(path, Some(super::winapi::PrivateKind::File))
    }
    #[cfg(not(windows))]
    {
        set_file_mode(path, 0o600)
    }
}

/// Restricts an existing directory to owner read/write/traverse (`0o700` on Unix; private DACL on
/// Windows).
pub fn set_private_dir_mode(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        windows_checks::set_path_private_dacl_anchored(path, Some(super::winapi::PrivateKind::Dir))
    }
    #[cfg(not(windows))]
    {
        set_file_mode(path, 0o700)
    }
}

/// Marks a file executable (`0o755` on Unix; no-op on non-Unix).
pub fn set_executable_mode(path: &Path) -> io::Result<()> {
    set_file_mode(path, 0o755)
}

/// Sets POSIX permission bits on Unix; on Windows applies a private DACL only for owner-only
/// modes, and does not pretend to have POSIX execute/group/other bits.
pub fn set_file_mode(path: &Path, mode: u32) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
    }
    #[cfg(windows)]
    {
        if !is_private_mode(mode) {
            return Ok(());
        }
        windows_checks::set_path_private_dacl_anchored(path, None)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (path, mode);
        Ok(())
    }
}

/// Returns the POSIX permission mode bits on Unix, or a reasonable fallback on non-Unix.
pub fn file_mode(meta: &Metadata) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode()
    }
    #[cfg(not(unix))]
    {
        if meta.is_dir() { 0o755 } else { 0o644 }
    }
}

/// Returns `true` if `path` appears executable on the current platform.
pub fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .is_ok_and(|meta| meta.is_file() && (meta.permissions().mode() & 0o111 != 0))
    }
    #[cfg(windows)]
    {
        let Ok(meta) = std::fs::metadata(path) else {
            return false;
        };
        if !meta.is_file() {
            return false;
        }
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        matches!(ext.as_str(), "exe" | "cmd" | "bat" | "ps1" | "com")
    }
    #[cfg(not(any(unix, windows)))]
    {
        std::fs::metadata(path).is_ok_and(|meta| meta.is_file())
    }
}

/// Returns `true` if `path` has any Unix execute bit set (always `false` on non-Unix).
pub fn has_unix_exec_bit(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}

/// Returns `OpenOptions` pre-configured with private mode (`0o600` on Unix).
pub fn open_options_private() -> OpenOptions {
    open_options_with_mode(0o600)
}

/// Returns `OpenOptions` pre-configured with `mode` on Unix.
pub fn open_options_with_mode(mode: u32) -> OpenOptions {
    let mut opts = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(mode);
    }
    #[cfg(not(unix))]
    {
        let _ = mode;
    }
    opts
}

/// Returns `OpenOptions` configured with `O_NOFOLLOW` and private mode `0o600` on Unix.
pub fn open_options_nofollow_private() -> OpenOptions {
    let mut opts = open_options_private();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32);
    }
    opts
}

/// Creates a directory (and parents if needed) with private permissions (`0o700` on Unix; private
/// DACL on directories created on Windows).
pub fn create_dir_all_private(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true).mode(0o700);
        builder.create(path)?;
        set_private_dir_mode(path)
    }
    #[cfg(windows)]
    {
        windows_checks::ensure_dir_all_anchored(path, true)?;
        set_private_dir_mode(path)
    }
    #[cfg(not(any(unix, windows)))]
    {
        std::fs::create_dir_all(path)
    }
}

/// Creates a single directory with private permissions (`0o700` on Unix; private DACL on Windows).
pub fn create_dir_private(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(windows)]
    {
        if is_special_path(path) {
            return Err(windows_checks::traversal_denied());
        }
        windows_checks::create_dir_path_private(path)
    }
    #[cfg(not(any(unix, windows)))]
    {
        std::fs::create_dir(path)
    }
}

/// Opens an existing file without following a final symlink.
pub fn open_nofollow(path: &Path, write: bool) -> io::Result<File> {
    #[cfg(unix)]
    {
        use rustix::fs::{Mode, OFlags, open};
        let access = if write {
            OFlags::RDWR
        } else {
            OFlags::RDONLY
        };
        let fd = open(
            path,
            access | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(io::Error::from)?;
        Ok(File::from(fd))
    }
    #[cfg(windows)]
    {
        if is_special_path(path) {
            return Err(windows_checks::traversal_denied());
        }
        let (parent, name) = windows_checks::path_parent(path)?;
        let file = super::winapi::open_child_any_read(&parent, &name, false, write)?;
        windows_checks::verify_regular_nofollow(&file)?;
        Ok(file)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let meta = std::fs::symlink_metadata(path)?;
        if meta.file_type().is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "refusing to follow symlink",
            ));
        }
        OpenOptions::new().read(true).write(write).open(path)
    }
}

/// Opens a file for reading with `O_NOFOLLOW | O_NONBLOCK` on Unix (prevents blocking on FIFOs),
/// rejecting special/pipe paths before opening on Windows.
pub fn open_nofollow_nonblock_read(path: &Path) -> io::Result<File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        OpenOptions::new()
            .read(true)
            .custom_flags((rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32)
            .open(path)
    }
    #[cfg(windows)]
    {
        open_nofollow(path, false)
    }
    #[cfg(not(any(unix, windows)))]
    {
        open_nofollow(path, false)
    }
}

/// Creates or truncates a file with private mode `0o600`, refusing to follow a symlink.
pub fn create_private_file(path: &Path) -> io::Result<File> {
    #[cfg(unix)]
    {
        use rustix::fs::{Mode, OFlags, open};
        let fd = open(
            path,
            OFlags::WRONLY | OFlags::CREATE | OFlags::TRUNC | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )
        .map_err(io::Error::from)?;
        Ok(File::from(fd))
    }
    #[cfg(windows)]
    {
        if is_special_path(path) {
            return Err(windows_checks::traversal_denied());
        }
        let (parent, name) = windows_checks::path_parent(path)?;
        let file = super::winapi::open_child_any_rw_dacl(
            &parent,
            &name,
            super::winapi::ChildCreate::OpenOrCreate,
            true,
            false,
        )?;
        windows_checks::verify_regular_nofollow(&file)?;
        super::winapi::set_handle_private_dacl(&file, super::winapi::PrivateKind::File)?;
        file.set_len(0)?;
        Ok(file)
    }
    #[cfg(not(any(unix, windows)))]
    {
        if let Ok(meta) = std::fs::symlink_metadata(path) {
            if meta.file_type().is_symlink() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "refusing to follow symlink",
                ));
            }
        }
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)
    }
}

/// Creates a brand-new file (`O_CREAT | O_EXCL | O_NOFOLLOW`, mode `0o600`; `CREATE_NEW` and a
/// private DACL on Windows).
pub fn create_new_private_file(path: &Path) -> io::Result<File> {
    #[cfg(unix)]
    {
        use rustix::fs::{Mode, OFlags, open};
        let fd = open(
            path,
            OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )
        .map_err(io::Error::from)?;
        Ok(File::from(fd))
    }
    #[cfg(windows)]
    {
        if is_special_path(path) {
            return Err(windows_checks::traversal_denied());
        }
        let (parent, name) = windows_checks::path_parent(path)?;
        let file = super::winapi::create_child_temp(&parent, &name, true)?;
        if let Err(error) = windows_checks::verify_regular_nofollow(&file) {
            let _ = super::winapi::mark_delete_on_close(&file);
            return Err(error);
        }
        Ok(file)
    }
    #[cfg(not(any(unix, windows)))]
    {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(path)
    }
}

/// Acquires an exclusive advisory lock on `file` (`flock` on Unix; `LockFileEx` on Windows).
pub fn lock_exclusive(file: &File) -> io::Result<()> {
    #[cfg(unix)]
    {
        rustix::fs::flock(file, rustix::fs::FlockOperation::LockExclusive).map_err(io::Error::from)
    }
    #[cfg(windows)]
    {
        super::winapi::lock_exclusive_file(file)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = file;
        Ok(())
    }
}

/// Releases an advisory lock on `file` (`flock` on Unix; `UnlockFileEx` on Windows).
pub fn unlock(file: &File) -> io::Result<()> {
    #[cfg(unix)]
    {
        rustix::fs::flock(file, rustix::fs::FlockOperation::Unlock).map_err(io::Error::from)
    }
    #[cfg(windows)]
    {
        super::winapi::unlock_file(file)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = file;
        Ok(())
    }
}

/// Sets `O_NONBLOCK` on an open file descriptor / pipe on Unix, `PIPE_NOWAIT` on Windows pipes, and
/// returns an honest error for unsupported handle types.
pub fn set_nonblocking<F>(fd: &F) -> io::Result<()>
where
    F: NonBlockTarget,
{
    fd.set_nonblocking_impl()
}

/// Helper trait for setting non-blocking mode on standard process pipes and files.
pub trait NonBlockTarget {
    fn set_nonblocking_impl(&self) -> io::Result<()>;
}

#[cfg(unix)]
impl<T: rustix::fd::AsFd> NonBlockTarget for T {
    fn set_nonblocking_impl(&self) -> io::Result<()> {
        let flags = rustix::fs::fcntl_getfl(self).map_err(io::Error::from)?;
        rustix::fs::fcntl_setfl(self, flags | rustix::fs::OFlags::NONBLOCK)
            .map_err(io::Error::from)
    }
}

#[cfg(windows)]
impl<T: std::os::windows::io::AsRawHandle> NonBlockTarget for T {
    fn set_nonblocking_impl(&self) -> io::Result<()> {
        super::winapi::set_nonblocking_raw(self.as_raw_handle())
    }
}

#[cfg(not(any(unix, windows)))]
impl<T> NonBlockTarget for T {
    fn set_nonblocking_impl(&self) -> io::Result<()> {
        Ok(())
    }
}

/// Returns `true` when an I/O error means "no data right now" rather than a real failure:
/// `WouldBlock` on Unix, and `ERROR_NO_DATA` (232) or `WouldBlock` on Windows pipes.
pub fn is_would_block(err: &io::Error) -> bool {
    #[cfg(unix)]
    {
        err.kind() == io::ErrorKind::WouldBlock
    }
    #[cfg(windows)]
    {
        super::winapi::is_would_block_raw(err)
    }
    #[cfg(not(any(unix, windows)))]
    {
        err.kind() == io::ErrorKind::WouldBlock
    }
}

/// Returns `true` if `err` represents `ELOOP` (too many symlink levels / `O_NOFOLLOW` hit), or the
/// Windows `ERROR_CANT_RESOLVE_FILENAME` traversal rejection.
pub fn is_eloop(err: &io::Error) -> bool {
    #[cfg(unix)]
    {
        rustix::io::Errno::from_io_error(err) == Some(rustix::io::Errno::LOOP)
    }
    #[cfg(windows)]
    {
        err.raw_os_error() == Some(1921)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = err;
        false
    }
}

/// Returns `true` if `meta` has exactly one hard link (on Unix), or `true` on non-Unix.
pub fn has_single_hardlink(meta: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        meta.nlink() == 1
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        true
    }
}

/// Returns `true` if `path` is an existing directory owned by the current user (on Unix), or an
/// existing non-reparse directory on Windows / existing directory on other non-Unix platforms.
pub fn is_dir_owned_by_current_user(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::symlink_metadata(path).is_ok_and(|meta| {
            meta.is_dir() && meta.uid() == rustix::process::geteuid().as_raw()
        })
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        std::fs::symlink_metadata(path).is_ok_and(|meta| {
            meta.is_dir() && meta.file_attributes() & 0x400 == 0
        })
    }
    #[cfg(not(any(unix, windows)))]
    {
        std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
    }
}

/// Returns the current effective user ID on Unix, or `0` on non-Unix.
pub fn current_uid() -> u32 {
    #[cfg(unix)]
    {
        rustix::process::geteuid().as_raw()
    }
    #[cfg(not(unix))]
    {
        0
    }
}

/// Converts an `OsStr` to raw bytes (zero-copy on Unix; lossy UTF-8 bytes on non-Unix).
pub fn os_str_bytes(s: &OsStr) -> Cow<'_, [u8]> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Cow::Borrowed(s.as_bytes())
    }
    #[cfg(not(unix))]
    {
        Cow::Owned(s.to_string_lossy().into_owned().into_bytes())
    }
}

/// Creates a symbolic link (`original` <- `link`).
pub fn create_symlink(original: &Path, link: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(original, link)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // A relative target is resolved relative to the directory that will hold the link, not
        // the process working directory.
        let stat_path = if original.is_absolute() {
            original.to_path_buf()
        } else {
            match link.parent() {
                Some(parent) if !parent.as_os_str().is_empty() => parent.join(original),
                _ => original.to_path_buf(),
            }
        };
        let is_dir = std::fs::symlink_metadata(&stat_path)
            .is_ok_and(|meta| meta.file_attributes() & 0x400 == 0 && meta.is_dir());
        super::winapi::create_symlink_w(original, link, is_dir)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (original, link);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "symlinks are not supported on this platform",
        ))
    }
}

/// Creates a symbolic link with an explicit target kind, for callers that already inspected the
/// source object through an anchored handle (Windows only).
#[cfg(windows)]
pub(crate) fn create_symlink_typed(
    original: &Path,
    link: &Path,
    is_dir: bool,
) -> io::Result<()> {
    super::winapi::create_symlink_w(original, link, is_dir)
}

/// Validates that `relative` is a clean relative path with no `..`, root, or prefix components,
/// and that no intermediate component under `root` is a symlink.
pub fn confined_join(root: &Path, relative: &Path) -> io::Result<PathBuf> {
    let mut cur = root.to_path_buf();
    for comp in relative.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(part) => {
                cur.push(part);
                if let Ok(meta) = std::fs::symlink_metadata(&cur) {
                    #[cfg(windows)]
                    {
                        use std::os::windows::fs::MetadataExt;
                        if meta.file_attributes() & 0x400 != 0 {
                            return Err(windows_checks::traversal_denied());
                        }
                    }
                    #[cfg(not(windows))]
                    {
                        if meta.file_type().is_symlink() {
                            return Err(io::Error::new(
                                io::ErrorKind::PermissionDenied,
                                "symlink traversal denied",
                            ));
                        }
                    }
                }
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "path escapes confined root",
                ));
            }
        }
    }
    Ok(cur)
}

/// Opens a regular file strictly beneath `root` without following any symlinks along the path.
pub fn open_beneath_read(root: &Path, relative: &Path) -> io::Result<File> {
    #[cfg(target_os = "linux")]
    {
        use rustix::fs::{Mode, OFlags, ResolveFlags, open, openat2};
        let dir = open(
            root,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(io::Error::from)?;
        let fd = openat2(
            &dir,
            relative,
            OFlags::RDONLY | OFlags::CLOEXEC,
            Mode::empty(),
            ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS,
        )
        .map_err(io::Error::from)?;
        Ok(File::from(fd))
    }
    #[cfg(windows)]
    {
        let names = windows_checks::components(relative, false)?;
        let (dirs, last) = names.split_at(names.len() - 1);
        let root_dir = windows_checks::open_root_verified(root)?;
        let parent = windows_checks::walk_dirs(root_dir, dirs)?;
        let file = super::winapi::open_child_any_read(&parent, &last[0], false, false)?;
        windows_checks::verify_regular_nofollow(&file)?;
        Ok(file)
    }
    #[cfg(all(not(target_os = "linux"), not(windows)))]
    {
        let full = confined_join(root, relative)?;
        open_nofollow(&full, false)
    }
}

/// Creates or truncates a private file strictly beneath `root` without following symlinks.
pub fn create_beneath_private(root: &Path, relative: &Path) -> io::Result<File> {
    #[cfg(target_os = "linux")]
    {
        use rustix::fs::{Mode, OFlags, ResolveFlags, open, openat2};
        let dir = open(
            root,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(io::Error::from)?;
        let fd = openat2(
            &dir,
            relative,
            OFlags::WRONLY | OFlags::CREATE | OFlags::TRUNC | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
            ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS,
        )
        .map_err(io::Error::from)?;
        Ok(File::from(fd))
    }
    #[cfg(windows)]
    {
        let names = windows_checks::components(relative, false)?;
        let (dirs, last) = names.split_at(names.len() - 1);
        let root_dir = windows_checks::open_root_verified(root)?;
        let parent = windows_checks::walk_dirs(root_dir, dirs)?;
        let file = super::winapi::open_child_any_rw_dacl(
            &parent,
            &last[0],
            super::winapi::ChildCreate::OpenOrCreate,
            true,
            false,
        )?;
        windows_checks::verify_regular_nofollow(&file)?;
        super::winapi::set_handle_private_dacl(&file, super::winapi::PrivateKind::File)?;
        file.set_len(0)?;
        Ok(file)
    }
    #[cfg(all(not(target_os = "linux"), not(windows)))]
    {
        let full = confined_join(root, relative)?;
        create_private_file(&full)
    }
}

/// Reads an absolute regular file (refusing symlinks, directories, and special files) up to
/// `max_bytes` as UTF-8.
pub fn safe_read_regular_utf8(path: &Path, max_bytes: usize) -> io::Result<String> {
    use std::io::Read;
    if !path.is_absolute() {
        return Err(io::Error::other("The path is not absolute"));
    }
    #[cfg(unix)]
    {
        use rustix::fs::{FileType, Mode, OFlags, fstat, open};
        let fd = open(
            path,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        let stat = fstat(&fd)?;
        if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
            return Err(io::Error::other(
                "Source must be a regular file, not a directory or special file",
            ));
        }
        if stat.st_size < 0 || (stat.st_size as u64) > (max_bytes as u64) {
            return Err(io::Error::other("File exceeds size limit"));
        }
        let file = File::from(fd);
        let mut bytes = Vec::with_capacity((stat.st_size as usize).min(max_bytes));
        file.take((max_bytes as u64) + 1).read_to_end(&mut bytes)?;
        if bytes.len() > max_bytes {
            return Err(io::Error::other("File exceeds size limit"));
        }
        String::from_utf8(bytes).map_err(|_| io::Error::other("File is not valid UTF-8"))
    }
    #[cfg(windows)]
    {
        if is_special_path(path) {
            return Err(io::Error::other(
                "Source must be a regular file, not a directory or special file",
            ));
        }
        let (parent, name) = windows_checks::path_parent(path)?;
        let file = super::winapi::open_child_any_read(&parent, &name, false, false)?;
        let tag = super::winapi::attr_tag(&file)?;
        if tag.attributes & 0x400 != 0 {
            match classify_reparse(tag.attributes, tag.reparse_tag) {
                ReparseClass::RejectReparse => return Err(windows_checks::traversal_denied()),
                ReparseClass::DataReparse => {
                    if tag.attributes & 0x10 != 0 {
                        return Err(windows_checks::traversal_denied());
                    }
                }
                ReparseClass::NotReparse => {}
            }
        }
        let kind = super::winapi::file_type(&file)?;
        if kind != 1 || tag.attributes & 0x10 != 0 {
            return Err(io::Error::other(
                "Source must be a regular file, not a directory or special file",
            ));
        }
        let (_attributes, size) = super::winapi::file_information(&file)?;
        if size > (max_bytes as u64) {
            return Err(io::Error::other("File exceeds size limit"));
        }
        let mut bytes = Vec::with_capacity((size as usize).min(max_bytes));
        file.take((max_bytes as u64) + 1).read_to_end(&mut bytes)?;
        if bytes.len() > max_bytes {
            return Err(io::Error::other("File exceeds size limit"));
        }
        String::from_utf8(bytes).map_err(|_| io::Error::other("File is not valid UTF-8"))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let meta = std::fs::symlink_metadata(path)?;
        if !meta.file_type().is_file() {
            return Err(io::Error::other(
                "Source must be a regular file, not a directory or special file",
            ));
        }
        if meta.len() > (max_bytes as u64) {
            return Err(io::Error::other("File exceeds size limit"));
        }
        let file = open_nofollow(path, false)?;
        let mut bytes = Vec::with_capacity((meta.len() as usize).min(max_bytes));
        file.take((max_bytes as u64) + 1).read_to_end(&mut bytes)?;
        if bytes.len() > max_bytes {
            return Err(io::Error::other("File exceeds size limit"));
        }
        String::from_utf8(bytes).map_err(|_| io::Error::other("File is not valid UTF-8"))
    }
}

/// Atomically writes `data` to an absolute regular file `path` (refusing symlinks or non-regular
/// destinations) using a sibling temporary file with prefix `temp_prefix`.
pub fn atomic_write_regular(path: &Path, data: &[u8], temp_prefix: &str) -> io::Result<()> {
    use std::io::Write;
    if !path.is_absolute() {
        return Err(io::Error::other("The path is not absolute"));
    }
    let parent = path.parent().ok_or_else(|| io::Error::other("No parent"))?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("No filename"))?;
    #[cfg(unix)]
    {
        use rustix::fs::{AtFlags, FileType, Mode, OFlags, open, openat, renameat, statat, unlinkat};
        let dir = open(
            parent,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        match statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile => {
                return Err(io::Error::other(
                    "Destination must be a regular file, not a symlink",
                ));
            }
            Err(e) if e != rustix::io::Errno::NOENT => return Err(e.into()),
            _ => {}
        }
        let temp = format!("{temp_prefix}{}", uuid::Uuid::new_v4());
        let fd = openat(
            &dir,
            temp.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )?;
        let result = (|| {
            let mut file = File::from(fd);
            file.write_all(data)?;
            file.sync_all()?;
            renameat(&dir, temp.as_str(), &dir, name)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = unlinkat(&dir, temp.as_str(), AtFlags::empty());
        }
        result
    }
    #[cfg(windows)]
    {
        let name_str = name
            .to_str()
            .ok_or_else(|| io::Error::other("No filename"))?;
        if is_special_path(path) || !valid_component(name_str) {
            return Err(windows_checks::traversal_denied());
        }
        let parent_handle = windows_checks::open_root_verified(parent)?;
        let existing = match super::winapi::open_child_any_read(&parent_handle, name_str, false, false)
        {
            Ok(file) => {
                windows_checks::verify_regular_no_reparse_at_all(&file)?;
                Some(file)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let temp_prefix_base = temp_prefix;
        let (temp_name, mut file) = (|| -> io::Result<(String, File)> {
            for _ in 0..64 {
                let name = format!("{temp_prefix_base}{}", uuid::Uuid::new_v4());
                if !valid_component(&name) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "invalid temporary file name",
                    ));
                }
                match super::winapi::create_child_temp(&parent_handle, &name, true) {
                    Ok(file) => return Ok((name, file)),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(error) => return Err(error),
                }
            }
            Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "could not reserve an unused temporary file",
            ))
        })()?;
        let write_result = file
            .write_all(data)
            .and_then(|()| super::winapi::flush_file(&file));
        let result = match write_result {
            Ok(()) => rename_replace_retrying(&file, &parent_handle, name_str, existing),
            Err(error) => {
                drop(existing);
                RenameReplaceOutcome::NotRenamed(error)
            }
        };
        if !result.is_renamed() {
            let _ = super::winapi::mark_delete_on_close(&file);
        }
        drop(file);
        let _ = temp_name;
        result.into_result()
    }
    #[cfg(not(any(unix, windows)))]
    {
        if let Ok(meta) = std::fs::symlink_metadata(path) {
            if !meta.file_type().is_file() {
                return Err(io::Error::other(
                    "Destination must be a regular file, not a symlink",
                ));
            }
        }
        let temp_path = parent.join(format!("{temp_prefix}{}", uuid::Uuid::new_v4()));
        let result = (|| {
            let mut file = create_new_private_file(&temp_path)?;
            file.write_all(data)?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&temp_path, path)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&temp_path);
        }
        result
    }
}

/// Ensures nested subdirectories `dirs` exist beneath `root` (with `0o700` mode, refusing
/// symlinks), then creates a brand-new `0o600` file `filename` inside the deepest directory.
pub fn create_confined_nested_file(
    root: &Path,
    dirs: &[&str],
    filename: &str,
) -> io::Result<(File, PathBuf)> {
    #[cfg(target_os = "linux")]
    {
        use rustix::fs::{Mode, OFlags, ResolveFlags, mkdirat, open, openat2};
        let dir_flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
        let resolve = ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS;
        let mut parent = File::from(open(root, dir_flags, Mode::empty())?);
        let mut out_path = root.to_path_buf();
        for part in dirs {
            let dir = match openat2(&parent, *part, dir_flags, Mode::empty(), resolve) {
                Err(rustix::io::Errno::NOENT) => {
                    match mkdirat(&parent, *part, Mode::from_bits_truncate(0o700)) {
                        Ok(()) | Err(rustix::io::Errno::EXIST) => {}
                        Err(e) => return Err(e.into()),
                    }
                    openat2(&parent, *part, dir_flags, Mode::empty(), resolve)?
                }
                Ok(fd) => fd,
                Err(e) => return Err(e.into()),
            };
            parent = File::from(dir);
            out_path.push(part);
        }
        let fd = openat2(
            &parent,
            filename,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
            resolve,
        )?;
        out_path.push(filename);
        Ok((File::from(fd), out_path))
    }
    #[cfg(windows)]
    {
        if !valid_component(filename) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid path component",
            ));
        }
        let mut current = windows_checks::open_root_verified(root)?;
        let mut out_path = root.to_path_buf();
        for part in dirs {
            if !valid_component(part) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid path component",
                ));
            }
            let dir = match super::winapi::open_child_dir(&current, part, false) {
                Ok(dir) => dir,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    match super::winapi::create_child_dir(&current, part, true) {
                        Ok(dir) => dir,
                        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                            super::winapi::open_child_dir(&current, part, false)?
                        }
                        Err(error) => return Err(error),
                    }
                }
                Err(error) => return Err(error),
            };
            windows_checks::verify_dir_no_reparse(&dir)?;
            current = dir;
            out_path.push(part);
        }
        let file = super::winapi::create_child_temp(&current, filename, true)?;
        if let Err(error) = windows_checks::verify_regular_nofollow(&file) {
            let _ = super::winapi::mark_delete_on_close(&file);
            return Err(error);
        }
        out_path.push(filename);
        Ok((file, out_path))
    }
    #[cfg(all(not(target_os = "linux"), not(windows)))]
    {
        let mut cur = root.to_path_buf();
        for part in dirs {
            cur = confined_join(&cur, Path::new(part))?;
            if !cur.exists() {
                create_dir_private(&cur)?;
            }
        }
        let file_path = confined_join(&cur, Path::new(filename))?;
        let file = create_new_private_file(&file_path)?;
        Ok((file, file_path))
    }
}

/// Walks `parts` one component at a time from `root` without following any symlink (using
/// `openat` + `O_NOFOLLOW | O_NONBLOCK` on Unix, or `confined_join` + `open_nofollow` elsewhere).
pub fn open_confined_components_read(root: &Path, parts: &[&OsStr]) -> io::Result<File> {
    if parts.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "empty path"));
    }
    #[cfg(unix)]
    {
        use rustix::fs::{Mode, OFlags, open, openat};
        let mut fd = open(
            root,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(io::Error::from)?;
        for (idx, name) in parts.iter().enumerate() {
            let mut flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
            if idx + 1 < parts.len() {
                flags |= OFlags::DIRECTORY;
            }
            fd = openat(&fd, *name, flags, Mode::empty()).map_err(io::Error::from)?;
        }
        Ok(File::from(fd))
    }
    #[cfg(windows)]
    {
        let mut names = Vec::with_capacity(parts.len());
        for part in parts {
            let text = part.to_str().ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "non-UTF-8 path component")
            })?;
            if !valid_component(text) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid path component",
                ));
            }
            names.push(text.to_owned());
        }
        let (dirs, last) = names.split_at(names.len() - 1);
        let root_dir = windows_checks::open_root_verified(root)?;
        let parent = windows_checks::walk_dirs(root_dir, dirs)?;
        let file = super::winapi::open_child_any_read(&parent, &last[0], false, false)?;
        windows_checks::verify_regular_nofollow(&file)?;
        Ok(file)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let mut rel = PathBuf::new();
        for part in parts {
            rel.push(part);
        }
        let full = confined_join(root, &rel)?;
        open_nofollow(&full, false)
    }
}

/// A handle to a confined root directory that prevents symlink escapes for operations beneath it.
///
/// On Linux and Windows this is backed by an open directory handle (`openat2` /
/// `NtCreateFile(RootDirectory)`); on other platforms it validates path components beneath the
/// root path.
pub struct ConfinedDir {
    #[cfg(any(target_os = "linux", windows))]
    dir: File,
    path: PathBuf,
}

impl ConfinedDir {
    /// Opens an existing directory as a confined root.
    pub fn open(root: &Path) -> io::Result<Self> {
        #[cfg(target_os = "linux")]
        {
            use rustix::fs::{Mode, OFlags, open};
            let fd = open(
                root,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(io::Error::from)?;
            Ok(Self {
                dir: File::from(fd),
                path: root.to_path_buf(),
            })
        }
        #[cfg(windows)]
        {
            let dir = super::winapi::open_root_dir(root)?;
            windows_checks::verify_dir_no_reparse(&dir)?;
            Ok(Self {
                dir,
                path: root.to_path_buf(),
            })
        }
        #[cfg(all(not(target_os = "linux"), not(windows)))]
        {
            let meta = std::fs::symlink_metadata(root)?;
            if !meta.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "confined root is not a directory",
                ));
            }
            Ok(Self {
                path: root.to_path_buf(),
            })
        }
    }

    /// Opens an existing child directory as a confined subdirectory.
    pub fn open_subdir(&self, name: &str) -> io::Result<Self> {
        #[cfg(target_os = "linux")]
        {
            use rustix::fs::{Mode, OFlags, ResolveFlags, openat2};
            let fd = openat2(
                &self.dir,
                name,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
                Mode::empty(),
                ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS,
            )
            .map_err(io::Error::from)?;
            Ok(Self {
                dir: File::from(fd),
                path: self.path.join(name),
            })
        }
        #[cfg(windows)]
        {
            let dir = super::winapi::open_child_dir(&self.dir, name, false)?;
            windows_checks::verify_dir_no_reparse(&dir)?;
            Ok(Self {
                dir,
                path: self.path.join(name),
            })
        }
        #[cfg(all(not(target_os = "linux"), not(windows)))]
        {
            let full = confined_join(&self.path, Path::new(name))?;
            Self::open(&full)
        }
    }

    /// Creates a child directory (`0o700`) if missing and opens it as a confined subdirectory.
    pub fn ensure_subdir(&self, name: &str) -> io::Result<Self> {
        #[cfg(target_os = "linux")]
        {
            use rustix::fs::{Mode, OFlags, ResolveFlags, mkdirat, openat2};
            match mkdirat(&self.dir, name, Mode::RUSR | Mode::WUSR | Mode::XUSR) {
                Ok(()) | Err(rustix::io::Errno::EXIST) => {}
                Err(e) => return Err(e.into()),
            }
            let fd = openat2(
                &self.dir,
                name,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
                Mode::empty(),
                ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS,
            )
            .map_err(io::Error::from)?;
            Ok(Self {
                dir: File::from(fd),
                path: self.path.join(name),
            })
        }
        #[cfg(windows)]
        {
            let dir = match super::winapi::open_child_dir(&self.dir, name, false) {
                Ok(dir) => dir,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    match super::winapi::create_child_dir(&self.dir, name, true) {
                        Ok(dir) => dir,
                        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                            super::winapi::open_child_dir(&self.dir, name, false)?
                        }
                        Err(error) => return Err(error),
                    }
                }
                Err(error) => return Err(error),
            };
            if let Err(error) = windows_checks::verify_dir_no_reparse(&dir) {
                let _ = super::winapi::mark_delete_on_close(&dir);
                return Err(error);
            }
            Ok(Self {
                dir,
                path: self.path.join(name),
            })
        }
        #[cfg(all(not(target_os = "linux"), not(windows)))]
        {
            let full = confined_join(&self.path, Path::new(name))?;
            if !full.exists() {
                create_dir_private(&full)?;
            }
            Self::open(&full)
        }
    }

    /// Creates a brand-new child directory (`0o700`, failing if it exists) and opens it.
    pub fn create_new_subdir(&self, name: &str) -> io::Result<Self> {
        #[cfg(target_os = "linux")]
        {
            use rustix::fs::{Mode, OFlags, ResolveFlags, mkdirat, openat2};
            mkdirat(&self.dir, name, Mode::RUSR | Mode::WUSR | Mode::XUSR)
                .map_err(io::Error::from)?;
            let fd = openat2(
                &self.dir,
                name,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
                Mode::empty(),
                ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS,
            )
            .map_err(io::Error::from)?;
            Ok(Self {
                dir: File::from(fd),
                path: self.path.join(name),
            })
        }
        #[cfg(windows)]
        {
            let dir = super::winapi::create_child_dir(&self.dir, name, true)?;
            if let Err(error) = windows_checks::verify_dir_no_reparse(&dir) {
                let _ = super::winapi::mark_delete_on_close(&dir);
                return Err(error);
            }
            Ok(Self {
                dir,
                path: self.path.join(name),
            })
        }
        #[cfg(all(not(target_os = "linux"), not(windows)))]
        {
            let full = confined_join(&self.path, Path::new(name))?;
            create_dir_private(&full)?;
            Self::open(&full)
        }
    }

    /// Opens a file for reading strictly beneath this directory (`O_NONBLOCK` on Linux).
    pub fn open_read(&self, rel: &Path, allow_symlinks_within_root: bool) -> io::Result<File> {
        #[cfg(target_os = "linux")]
        {
            use rustix::fs::{Mode, OFlags, ResolveFlags, openat2};
            let resolve = ResolveFlags::BENEATH
                | ResolveFlags::NO_MAGICLINKS
                | if allow_symlinks_within_root {
                    ResolveFlags::empty()
                } else {
                    ResolveFlags::NO_SYMLINKS
                };
            let fd = openat2(
                &self.dir,
                rel,
                OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK,
                Mode::empty(),
                resolve,
            )
            .map_err(io::Error::from)?;
            Ok(File::from(fd))
        }
        #[cfg(windows)]
        {
            let names = windows_checks::components(rel, false)?;
            let (dirs, last) = names.split_at(names.len() - 1);
            if allow_symlinks_within_root {
                let root_final = super::winapi::final_path(&self.dir)?;
                let root_text = root_final.to_string_lossy().into_owned();
                let mut current = self.dir.try_clone()?;
                for name in dirs {
                    let next = super::winapi::open_child_dir(&current, name, true)?;
                    let next_final = super::winapi::final_path(&next)?;
                    if !path_strictly_within(
                        &root_text,
                        &next_final.to_string_lossy(),
                    ) {
                        return Err(windows_checks::traversal_denied());
                    }
                    current = next;
                }
                let metadata_file =
                    super::winapi::open_child_any_metadata(&current, &last[0], true)?;
                let metadata_final = super::winapi::final_path(&metadata_file)?;
                if !path_strictly_within(&root_text, &metadata_final.to_string_lossy()) {
                    return Err(windows_checks::traversal_denied());
                }
                windows_checks::verify_regular_nofollow(&metadata_file)?;
                drop(metadata_file);
                let file = super::winapi::open_child_any_read(&current, &last[0], true, false)?;
                let file_final = super::winapi::final_path(&file)?;
                if !path_strictly_within(&root_text, &file_final.to_string_lossy()) {
                    return Err(windows_checks::traversal_denied());
                }
                windows_checks::verify_regular_nofollow(&file)?;
                Ok(file)
            } else {
                let current = self.dir.try_clone()?;
                let parent = windows_checks::walk_dirs(current, dirs)?;
                let file = super::winapi::open_child_any_read(&parent, &last[0], false, false)?;
                windows_checks::verify_regular_nofollow(&file)?;
                Ok(file)
            }
        }
        #[cfg(all(not(target_os = "linux"), not(windows)))]
        {
            let _ = allow_symlinks_within_root;
            let full = confined_join(&self.path, rel)?;
            open_nofollow(&full, false)
        }
    }

    /// Opens or creates a file for writing strictly beneath this directory (never following symlinks).
    pub fn open_write(&self, rel: &Path, create: bool, excl: bool, mode: u32) -> io::Result<File> {
        #[cfg(target_os = "linux")]
        {
            use rustix::fs::{Mode, OFlags, ResolveFlags, openat2};
            let mut flags = OFlags::WRONLY | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOFOLLOW;
            if create {
                flags |= OFlags::CREATE;
            }
            if excl {
                flags |= OFlags::EXCL;
            }
            let file_mode = if create {
                Mode::from_bits_truncate(mode)
            } else {
                Mode::empty()
            };
            let fd = openat2(
                &self.dir,
                rel,
                flags,
                file_mode,
                ResolveFlags::BENEATH | ResolveFlags::NO_MAGICLINKS | ResolveFlags::NO_SYMLINKS,
            )
            .map_err(io::Error::from)?;
            Ok(File::from(fd))
        }
        #[cfg(windows)]
        {
            let names = windows_checks::components(rel, false)?;
            let (dirs, last) = names.split_at(names.len() - 1);
            let current = self.dir.try_clone()?;
            let parent = windows_checks::walk_dirs(current, dirs)?;
            let disposition = if excl {
                super::winapi::ChildCreate::CreateNew
            } else if create {
                super::winapi::ChildCreate::OpenOrCreate
            } else {
                super::winapi::ChildCreate::Open
            };
            let private = create && is_private_mode(mode);
            let file = super::winapi::open_child_file_write(
                &parent,
                &last[0],
                disposition,
                private,
                false,
            )?;
            windows_checks::verify_regular_nofollow(&file)?;
            Ok(file)
        }
        #[cfg(all(not(target_os = "linux"), not(windows)))]
        {
            let full = confined_join(&self.path, rel)?;
            let mut opts = open_options_with_mode(mode);
            opts.write(true);
            if excl {
                opts.create_new(true);
            } else if create {
                opts.create(true);
            }
            opts.open(&full)
        }
    }

    /// Lists entry names in a subdirectory strictly beneath this root.
    pub fn list_dir(&self, rel: &Path) -> io::Result<Vec<String>> {
        #[cfg(target_os = "linux")]
        {
            use rustix::fs::{Dir, Mode, OFlags, ResolveFlags, openat2};
            let fd = openat2(
                &self.dir,
                rel,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NONBLOCK,
                Mode::empty(),
                ResolveFlags::BENEATH | ResolveFlags::NO_MAGICLINKS,
            )
            .map_err(io::Error::from)?;
            let mut dir = Dir::read_from(&fd).map_err(io::Error::from)?;
            let mut names = Vec::new();
            while let Some(entry) = dir.next() {
                let entry = entry.map_err(io::Error::from)?;
                let name = entry.file_name().to_string_lossy();
                if name != "." && name != ".." {
                    names.push(name.into_owned());
                }
            }
            Ok(names)
        }
        #[cfg(windows)]
        {
            let names = windows_checks::components(rel, true)?;
            if names.is_empty() {
                super::winapi::list_directory(&self.dir)
            } else {
                let current = self.dir.try_clone()?;
                let target = windows_checks::walk_dirs(current, &names)?;
                super::winapi::list_directory(&target)
            }
        }
        #[cfg(all(not(target_os = "linux"), not(windows)))]
        {
            let full = confined_join(&self.path, rel)?;
            let mut names = Vec::new();
            for entry in std::fs::read_dir(&full)? {
                let entry = entry?;
                names.push(entry.file_name().to_string_lossy().into_owned());
            }
            Ok(names)
        }
    }

    /// Renames `old` to `new` within this directory without replacing an existing destination.
    pub fn rename_noreplace(&self, old: &str, new: &str) -> io::Result<()> {
        #[cfg(target_os = "linux")]
        {
            rustix::fs::renameat_with(
                &self.dir,
                old,
                &self.dir,
                new,
                rustix::fs::RenameFlags::NOREPLACE,
            )
            .map_err(io::Error::from)
        }
        #[cfg(windows)]
        {
            let source = super::winapi::open_child_for_rename(&self.dir, old)?;
            let tag = super::winapi::attr_tag(&source)?;
            if tag.attributes & 0x400 != 0 {
                return Err(windows_checks::traversal_denied());
            }
            let result = super::winapi::rename_handle(&source, &self.dir, new, false);
            drop(source);
            result
        }
        #[cfg(all(not(target_os = "linux"), not(windows)))]
        {
            let from = confined_join(&self.path, Path::new(old))?;
            let to = confined_join(&self.path, Path::new(new))?;
            if to.exists() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "destination already exists",
                ));
            }
            std::fs::rename(from, to)
        }
    }

    /// Renames `old` to `new` within this directory, replacing an existing regular destination.
    pub fn rename_replace(&self, old: &str, new: &str) -> io::Result<()> {
        #[cfg(target_os = "linux")]
        {
            rustix::fs::renameat_with(
                &self.dir,
                old,
                &self.dir,
                new,
                rustix::fs::RenameFlags::empty(),
            )
            .map_err(io::Error::from)
        }
        #[cfg(windows)]
        {
            let target = match super::winapi::open_child_any_read(&self.dir, new, false, false) {
                Ok(file) => {
                    windows_checks::verify_regular_no_reparse_at_all(&file)?;
                    Some(file)
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => return Err(error),
            };
            let source = super::winapi::open_child_for_rename(&self.dir, old)?;
            let tag = super::winapi::attr_tag(&source)?;
            if tag.attributes & 0x400 != 0 {
                return Err(windows_checks::traversal_denied());
            }
            let result = rename_replace_retrying(&source, &self.dir, new, target);
            drop(source);
            result.into_result()
        }
        #[cfg(all(not(target_os = "linux"), not(windows)))]
        {
            let from = confined_join(&self.path, Path::new(old))?;
            let to = confined_join(&self.path, Path::new(new))?;
            std::fs::rename(from, to)
        }
    }

    /// Unlinks a file name within this directory.
    pub fn unlink(&self, name: &str) -> io::Result<()> {
        #[cfg(target_os = "linux")]
        {
            rustix::fs::unlinkat(&self.dir, name, rustix::fs::AtFlags::empty())
                .map_err(io::Error::from)
        }
        #[cfg(windows)]
        {
            let file = super::winapi::open_child_file_delete(&self.dir, name)?;
            windows_checks::verify_regular_no_reparse_at_all(&file)?;
            super::winapi::mark_delete_on_close(&file)?;
            drop(file);
            Ok(())
        }
        #[cfg(all(not(target_os = "linux"), not(windows)))]
        {
            let full = confined_join(&self.path, Path::new(name))?;
            std::fs::remove_file(full)
        }
    }

    /// Returns a cloned handle to this confined directory.
    pub fn try_clone(&self) -> io::Result<Self> {
        #[cfg(target_os = "linux")]
        {
            Ok(Self {
                dir: self.dir.try_clone()?,
                path: self.path.clone(),
            })
        }
        #[cfg(windows)]
        {
            Ok(Self {
                dir: self.dir.try_clone()?,
                path: self.path.clone(),
            })
        }
        #[cfg(all(not(target_os = "linux"), not(windows)))]
        {
            Ok(Self {
                path: self.path.clone(),
            })
        }
    }

    /// Returns a filesystem path referring to this open directory (`/proc/self/fd/<fd>` on Linux
    /// so operations stay pinned to the fd; `GetFinalPathNameByHandleW` on Windows, informative
    /// only; the directory's path on other platforms).
    pub fn fd_path(&self) -> PathBuf {
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsRawFd;
            PathBuf::from(format!("/proc/self/fd/{}", self.dir.as_raw_fd()))
        }
        #[cfg(windows)]
        {
            super::winapi::final_path(&self.dir).unwrap_or_else(|_| self.path.clone())
        }
        #[cfg(all(not(target_os = "linux"), not(windows)))]
        {
            self.path.clone()
        }
    }
}

/// Opens or creates a private file on Windows, refusing any reparse point and regular-only
/// non-regular object (used by the store file lock).
#[cfg(windows)]
pub fn open_private_nofollow(path: &Path, write: bool, create: bool) -> io::Result<File> {
    if is_special_path(path) {
        return Err(windows_checks::traversal_denied());
    }
    let (parent, name) = windows_checks::path_parent(path)?;
    let file = if create {
        let _ = write;
        super::winapi::open_child_any_rw(
            &parent,
            &name,
            super::winapi::ChildCreate::OpenOrCreate,
            true,
            false,
        )?
    } else {
        super::winapi::open_child_any_read(&parent, &name, false, write)?
    };
    windows_checks::verify_regular_nofollow(&file)?;
    Ok(file)
}

/// Removes a file by opening its parent directory handle and deleting the leaf by handle,
/// rejecting reparse points without touching their target.
#[cfg(windows)]
pub fn remove_nofollow(path: &Path) -> io::Result<()> {
    if is_special_path(path) {
        return Err(windows_checks::traversal_denied());
    }
    let (parent, name) = windows_checks::path_parent(path)?;
    let file = super::winapi::open_child_file_delete(&parent, &name)?;
    windows_checks::verify_regular_no_reparse_at_all(&file)?;
    super::winapi::mark_delete_on_close(&file)?;
    drop(file);
    Ok(())
}

