use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};

use ada_domain::{MAX_PATCH_FILES, Patch, TaskId, check_path};
use ada_store::{DATABASE_FILE, Store};
use crate::platform::fs::ConfinedDir;
use tempfile::TempDir;

use super::{
    PATCH_CAP, PatchError, is_binary, is_build_output, prepare_change, safe_relative, save,
};

const WORKSPACE_CAP: usize = 128 * 1024 * 1024;
const MAX_WORKSPACE_FILES: usize = 8_000;
/// Where a delegation's private copy lives inside the project's own `.ada` folder.
const DELEGATIONS: &str = "delegations";
const BUILD_MARKERS: &[&str] = &[
    "Makefile",
    "makefile",
    "GNUmakefile",
    "CMakeLists.txt",
    "meson.build",
    "build.sh",
    "configure",
    "SConstruct",
    "build.ninja",
];

/// The two trees must have separate lifetimes and mount scopes. Only work is mounted.
///
/// The specialist works in `<project>/.ada/delegations/<id>/work/`. The snapshot and any saved
/// output stay outside the mount.
#[derive(Debug)]
pub(crate) struct WorkspaceCopy {
    work: DelegationCopy,
    snapshot: TempDir,
    project: PathBuf,
    data_dir: PathBuf,
    originals: BTreeSet<String>,
}

pub(crate) struct WorkspacePatch {
    pub patch: Option<Patch>,
    pub skipped: BTreeSet<String>,
}

/// A delegation's working directory and the parent it shares with any retained output.
#[derive(Debug)]
struct DelegationCopy {
    root: PathBuf,
    path: PathBuf,
    /// `<project>/.ada` when this copy made it; an empty one goes with the copy.
    created: Option<PathBuf>,
}

impl DelegationCopy {
    fn create(project: &Path) -> Result<Self, PatchError> {
        let (ada, created) = private_dir(project, ".ada")?;
        let (delegations, _) = private_dir(&ada, DELEGATIONS)?;
        let root = delegations.join(uuid::Uuid::new_v4().to_string());
        crate::platform::fs::create_dir_private(&root)?;
        let copy = Self {
            path: root.join("work"),
            root,
            created: created.then_some(ada),
        };
        crate::platform::fs::create_dir_private(copy.path())?;
        Ok(copy)
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for DelegationCopy {
    fn drop(&mut self) {
        if fs::remove_dir_all(&self.path).is_err() {
            // A folder the specialist left without its write bit blocks the removal: give the
            // folders their owner bits back and try once more, never following a link.
            make_writable(&self.path);
            let _ = fs::remove_dir_all(&self.path);
        }
        // A saved out/ keeps the delegation's root. Other live or retained delegations keep
        // their shared parent.
        let _ = fs::remove_dir(&self.root);
        if let Some(delegations) = self.root.parent() {
            let _ = fs::remove_dir(delegations);
        }
        if let Some(ada) = &self.created {
            let _ = fs::remove_dir(ada);
        }
    }
}

/// Gives the owner of every folder under `root` its read, write and execute bits, so a copy the
/// specialist locked can still be removed. Files are left alone: their folder can delete them.
fn make_writable(root: &Path) {
    let _ = crate::platform::fs::set_private_dir_mode(root);
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            make_writable(&entry.path());
        }
    }
}

/// `<base>/<name>` as a real folder of this user; `true` says this call created it. A link or a
/// file with that name is refused instead of followed.
fn private_dir(base: &Path, name: &str) -> Result<(PathBuf, bool), PatchError> {
    let path = base.join(name);
    // Another delegation of the same project may create `.ada` or `delegations` between the
    // check and the create, so a taken name is read again instead of reported as an error.
    for _ in 0..2 {
        match fs::symlink_metadata(&path) {
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    return Err(PatchError::rejected(format!(
                        "{} is a link or not a folder, so no private copy was made",
                        path.display()
                    )));
                }
                return Ok((path, false));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                match crate::platform::fs::create_dir_private(&path) {
                    Ok(()) => return Ok((path, true)),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(error) => return Err(error.into()),
                }
            }
            Err(error) => return Err(error.into()),
        }
    }
    Err(PatchError::rejected(format!(
        "{} could not be made a folder for the private copy",
        path.display()
    )))
}

impl WorkspaceCopy {
    pub(crate) fn new(
        project: &Path,
        data_dir: &Path,
        requested: &[String],
    ) -> Result<Self, PatchError> {
        let project = project.canonicalize()?;
        let data_dir = data_dir.canonicalize()?;
        let work = DelegationCopy::create(&project)?;
        let snapshot = tempfile::Builder::new()
            .prefix(".ada-delegation-snapshot-")
            .tempdir_in(&data_dir)?;
        fs::create_dir(snapshot.path().join("files"))?;
        let mut workspace = Self {
            work,
            snapshot,
            project,
            data_dir,
            originals: BTreeSet::new(),
        };
        let source = ConfinedDir::open(&workspace.project)?;
        let mut budget = WORKSPACE_CAP;
        let mut build_roots = BTreeSet::new();
        for path in requested {
            check_path(path)?;
            let relative = Path::new(path);
            // What the copy never carries is skipped before its path is resolved: `.ada` holds the
            // app's own files and the copy being made. Only an explicitly named file directly
            // inside the project's target/ is eligible there.
            if workspace.excluded(relative, target_artifact(relative)) {
                continue;
            }
            let path = safe_relative(path)?;
            let path = path
                .to_str()
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "non-UTF-8 path"))?;
            if workspace.originals.contains(path)
                || workspace.originals.len() == MAX_WORKSPACE_FILES
            {
                continue;
            }
            workspace.copy_file(&source, path, &mut budget, true)?;
            if let Some(dir) = Path::new(path).parent() {
                if BUILD_MARKERS.iter().any(|name| {
                    let marker = dir.join(name);
                    !workspace.excluded(&marker, false)
                        && marker
                            .to_str()
                            .is_some_and(|m| open_regular(&source, m).is_ok())
                }) {
                    build_roots.insert(dir.to_owned());
                }
            }
        }
        for dir in build_roots {
            workspace.copy_siblings(&source, dir, &mut budget)?;
        }
        Ok(workspace)
    }

    pub(crate) fn path(&self) -> &Path {
        self.work.path()
    }

    pub(crate) fn private_paths(&self) -> [&Path; 2] {
        [&self.project, &self.data_dir]
    }

    pub(crate) fn copied_in(&self) -> &BTreeSet<String> {
        &self.originals
    }

    fn excluded(&self, relative: &Path, allow_root_target: bool) -> bool {
        let relative = relative.strip_prefix(".").unwrap_or(relative);
        let skip = usize::from(allow_root_target && relative.starts_with("target"));
        if relative
            .iter()
            .skip(skip)
            .any(|part| excluded_name(&part.to_string_lossy()))
        {
            return true;
        }
        if self.project == self.data_dir {
            return relative.iter().next().is_some_and(|name| {
                let name = name.to_string_lossy();
                // Match the app databases and their SQLite sidecars at the data root.
                name == "patches"
                    || [DATABASE_FILE, "rea-harness.db", "hfr.db"]
                        .iter()
                        .any(|base| {
                            name.strip_prefix(base).is_some_and(|suffix| {
                                matches!(suffix, "" | "-wal" | "-shm" | "-journal")
                            })
                        })
            });
        }
        self.data_dir
            .strip_prefix(&self.project)
            .is_ok_and(|data| relative.starts_with(data))
    }

    fn copy_siblings(
        &mut self,
        source: &ConfinedDir,
        dir: PathBuf,
        budget: &mut usize,
    ) -> Result<(), PatchError> {
        let mut dirs = vec![dir];
        while let Some(dir) = dirs.pop() {
            let mut entries =
                fs::read_dir(self.project.join(&dir))?.collect::<Result<Vec<_>, _>>()?;
            entries.sort_by_key(|entry| entry.file_name());
            for entry in entries {
                if self.originals.len() == MAX_WORKSPACE_FILES || *budget == 0 {
                    return Ok(());
                }
                let name = entry.file_name();
                let Some(name) = name.to_str() else { continue };
                let path = dir.join(name);
                if name.starts_with('.') || self.excluded(&path, false) {
                    continue;
                }
                let kind = entry.file_type()?;
                if kind.is_dir() {
                    dirs.push(path);
                } else if kind.is_file()
                    && let Some(path) = path.to_str()
                    && !self.originals.contains(path)
                    && check_path(path).is_ok()
                {
                    self.copy_file(source, path, budget, false)?;
                }
            }
        }
        Ok(())
    }

    fn copy_file(
        &mut self,
        source: &ConfinedDir,
        path: &str,
        budget: &mut usize,
        required: bool,
    ) -> Result<(), PatchError> {
        let file = open_regular(source, path)?;
        let meta = file.metadata()?;
        if meta.len() > *budget as u64 && !required {
            return Ok(());
        }
        let Some(bytes) = read_bounded(file, budget)? else {
            if !required {
                return Ok(());
            }
            // Legacy main.error.patchTooLargeWorkspace.
            return Err(PatchError::rejected(
                "The workspace grew past {mb} MB, so no patch was proposed."
                    .replace("{mb}", &(WORKSPACE_CAP / 1024 / 1024).to_string()),
            ));
        };
        let mode = crate::platform::fs::file_mode(&meta);
        let snapshot = self.snapshot.path().join("files");
        for (root, permissions) in [
            (self.work.path(), (mode & 0o777) | 0o600),
            (snapshot.as_path(), (mode & 0o111) | 0o400),
        ] {
            let target = root.join(path);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&target, &bytes)?;
            crate::platform::fs::set_file_mode(&target, permissions)?;
        }
        self.originals.insert(path.to_owned());
        Ok(())
    }

    pub(crate) fn save_patch(
        &self,
        store: &Store,
        task_id: &TaskId,
        step_id: &str,
    ) -> Result<WorkspacePatch, PatchError> {
        let (returned, mut skipped) = self.returned_files(false)?;
        let copy = ConfinedDir::open(self.path())?;
        let snapshot = ConfinedDir::open(&self.snapshot.path().join("files"))?;
        let mut before_budget = WORKSPACE_CAP;
        let mut patch_size = 0;
        let mut changes = Vec::new();
        for path in self
            .originals
            .iter()
            .chain(returned.difference(&self.originals))
        {
            if Path::new(path)
                .ancestors()
                .filter_map(Path::to_str)
                .any(|p| skipped.contains(p))
            {
                continue;
            }
            let before = if self.originals.contains(path) {
                let version = read_version(&snapshot, path, &mut before_budget)?
                    .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))?;
                Some(version)
            } else {
                if changes.len() == MAX_PATCH_FILES {
                    skipped.insert(path.clone());
                    continue;
                }
                None
            };
            let old = before.as_ref().map(|(bytes, _)| bytes.as_slice());
            let after = if returned.contains(path) {
                // Read enough to detect unchanged originals even when the patch is full.
                let mut budget = (PATCH_CAP - patch_size).max(old.map_or(0, <[u8]>::len));
                match read_version(&copy, path, &mut budget) {
                    Ok(Some(version)) => Some(version),
                    Ok(None) => {
                        skipped.insert(path.clone());
                        continue;
                    }
                    Err(PatchError::Io(error))
                        if error.kind() == io::ErrorKind::PermissionDenied =>
                    {
                        skipped.insert(path.clone());
                        continue;
                    }
                    Err(error) => return Err(error),
                }
            } else {
                None
            };
            let new = after.as_ref().map(|(bytes, _)| bytes.as_slice());
            if old == new {
                continue;
            }
            let output = after
                .as_ref()
                .or(before.as_ref())
                .is_some_and(|(bytes, mode)| is_build_output(path, bytes, *mode));
            let became_binary =
                old.is_some_and(|bytes| !is_binary(bytes)) && new.is_some_and(is_binary);
            let size = old.map_or(0, <[u8]>::len) + new.map_or(0, <[u8]>::len);
            if output
                || became_binary
                || changes.len() == MAX_PATCH_FILES
                || size > PATCH_CAP - patch_size
            {
                skipped.insert(path.clone());
                continue;
            }
            if let Some(change) = prepare_change(
                path.clone(),
                before.map(|(bytes, _)| bytes),
                after.map(|(bytes, _)| bytes),
                &mut patch_size,
            )? {
                changes.push(change);
            }
        }
        let patch = (!changes.is_empty())
            .then(|| save(store, task_id, step_id, changes))
            .transpose()?;
        Ok(WorkspacePatch { patch, skipped })
    }

    /// Preserve regular files with new contents, including binary artifacts. Publish the output
    /// directory only after all selected files have been written successfully.
    pub(crate) fn save_outputs(&self) -> Result<(Vec<String>, BTreeSet<String>), PatchError> {
        let (returned, mut skipped) = self.returned_files(true)?;
        let copy = ConfinedDir::open(self.path())?;
        let snapshot = ConfinedDir::open(&self.snapshot.path().join("files"))?;
        let staging = tempfile::Builder::new()
            .prefix(".out-")
            .tempdir_in(&self.work.root)?;
        let out = self.work.root.join("out");
        let relative_out = out
            .strip_prefix(&self.project)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "output outside project"))?;
        let mut produced = Vec::new();
        let mut before_budget = WORKSPACE_CAP;
        let mut out_budget = WORKSPACE_CAP;
        // As with patches, edits to copied-in files get space before newly generated files.
        for path in self
            .originals
            .intersection(&returned)
            .chain(returned.difference(&self.originals))
        {
            let before = if self.originals.contains(path) {
                let file = open_regular(&snapshot, path)?;
                read_bounded(file, &mut before_budget)?
            } else {
                None
            };
            let mut budget = out_budget.max(before.as_ref().map_or(0, Vec::len));
            let bytes = match read_version(&copy, path, &mut budget) {
                Ok(Some((bytes, _))) => bytes,
                Ok(None) => {
                    skipped.insert(path.clone());
                    continue;
                }
                Err(PatchError::Io(error)) if error.kind() == io::ErrorKind::PermissionDenied => {
                    skipped.insert(path.clone());
                    continue;
                }
                Err(error) => return Err(error),
            };
            if before.as_ref() == Some(&bytes) {
                continue;
            }
            if bytes.len() > out_budget {
                skipped.insert(path.clone());
                continue;
            }
            let destination = staging.path().join(path);
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)?;
            }
            crate::platform::fs::open_options_with_mode(0o600)
                .write(true)
                .create_new(true)
                .open(destination)?
                .write_all(&bytes)?;
            out_budget -= bytes.len();
            let output_path = relative_out.join(path);
            let output_str = output_path.to_str().ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "non-UTF-8 output path")
            })?;
            produced.push(output_str.to_owned());
        }
        if !produced.is_empty() {
            fs::rename(staging.path(), out)?;
            produced.sort_unstable();
        }
        Ok((produced, skipped))
    }

    fn returned_files(
        &self,
        preserve_outputs: bool,
    ) -> Result<(BTreeSet<String>, BTreeSet<String>), PatchError> {
        let mut files = BTreeSet::new();
        let mut skipped = BTreeSet::new();
        let original_dirs: BTreeSet<_> = self
            .originals
            .iter()
            .flat_map(|path| Path::new(path).ancestors().skip(1))
            .collect();
        // Reserve space for copied-in files so generated paths cannot hide edits or deletions.
        let mut remaining = MAX_WORKSPACE_FILES - self.originals.len();
        let mut dirs = vec![self.path().to_owned()];
        while let Some(dir) = dirs.pop() {
            let mut entries = fs::read_dir(dir)?.collect::<Result<Vec<_>, _>>()?;
            entries.sort_by_key(|entry| entry.file_name());
            let pending_dirs = dirs.len();
            for entry in entries {
                let path = entry.path();
                let relative = path
                    .strip_prefix(self.path())
                    .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "entry outside work"))?;
                let name = relative.to_string_lossy();
                let kind = entry.file_type()?;
                let original = self.originals.contains(name.as_ref());
                let new_path = !original && !original_dirs.contains(relative);
                let over_limit = new_path && remaining == 0;
                if new_path && !over_limit {
                    remaining -= 1;
                }
                if relative.to_str().is_none()
                    || check_path(&name).is_err()
                    || self.excluded(relative, preserve_outputs)
                    || over_limit
                    || (!preserve_outputs
                        && ((kind.is_dir() && original)
                            || (!kind.is_dir() && original_dirs.contains(relative))))
                {
                    skipped.insert(name.into_owned());
                } else if kind.is_dir() {
                    dirs.push(path);
                } else if kind.is_file() {
                    // Generated objects and libraries may be too large to read.
                    if !preserve_outputs && is_build_output(&name, &[], 0) && !original {
                        skipped.insert(name.into_owned());
                    } else {
                        files.insert(name.into_owned());
                    }
                } else {
                    skipped.insert(name.into_owned());
                }
            }
            dirs[pending_dirs..].reverse();
        }
        Ok((files, skipped))
    }
}

fn target_artifact(relative: &Path) -> bool {
    let relative = relative.strip_prefix(".").unwrap_or(relative);
    let mut parts = relative.components();
    matches!(parts.next(), Some(Component::Normal(name)) if name == "target")
        && matches!(parts.next(), Some(Component::Normal(_)))
        && parts.next().is_none()
}

fn excluded_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        ".ada"
            | ".git"
            | ".env"
            | ".orchestrator"
            | "node_modules"
            | "target"
            | ".venv"
            | "venv"
            | "__pycache__"
            | ".cache"
            | ".pytest_cache"
            | ".mypy_cache"
            | ".ruff_cache"
            | ".runtime"
            | ".next"
            | ".turbo"
    ) || lower.starts_with(".env.")
        || lower.starts_with(".ada-delegation-")
        || lower.strip_prefix("git~").is_some_and(|suffix| {
            !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit())
        })
}

fn open_regular(root: &ConfinedDir, path: &str) -> Result<File, PatchError> {
    let file = root.open_read(Path::new(path), false)?;
    if !file.metadata()?.is_file() {
        return Err(PatchError::rejected(format!(
            "{path} is not a regular file"
        )));
    }
    Ok(file)
}

fn read_version(
    root: &ConfinedDir,
    path: &str,
    budget: &mut usize,
) -> Result<Option<(Vec<u8>, u32)>, PatchError> {
    let file = open_regular(root, path)?;
    let mode = crate::platform::fs::file_mode(&file.metadata()?);
    Ok(read_bounded(file, budget)?.map(|bytes| (bytes, mode)))
}

fn read_bounded(file: File, budget: &mut usize) -> io::Result<Option<Vec<u8>>> {
    if file.metadata()?.len() > *budget as u64 {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    file.take(*budget as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > *budget {
        return Ok(None);
    }
    *budget -= bytes.len();
    Ok(Some(bytes))
}

