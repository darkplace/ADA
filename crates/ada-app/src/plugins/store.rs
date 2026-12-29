//! The plugin store: one folder per plugin under `<dataDir>/plugins/<id>`, a lock file with the
//! installed versions, digests and enablement, and an install that either lands whole or not at all.
//!
//! Layout (the legacy layout, `src/main/plugins/store.ts`):
//!
//! ```text
//! <dataDir>/plugins/plugins.json   # {version:1, plugins:[…]} 0600
//! <dataDir>/plugins/<id>/          # the installed copy 0700
//! <dataDir>/plugins/<id>/data/     # the plugin's private data 0700
//! ```
//!
//! The lock entry is `{id, dir, digest, installedAt, enabled, signed, manifest}`. `dir` is
//! always derived from `id` when reading, so a tampered or moved lock cannot point the store at a
//! folder outside `<dataDir>/plugins`.
//!
//! Install is atomic: the source is copied into `.install-<id>-<uuid>`, its digest is computed,
//! its checksum is compared, the previous `data/` is carried over, and only then does it replace
//! `<id>` (the old folder is renamed aside and removed after the swap, and restored if the swap
//! fails). A failure removes the temporary folder and leaves the installed plugin untouched.
//!
//! The digest is deterministic: SHA-256 over the relative path of every regular file, a NUL, the
//! SHA-256 of its content and a newline, files ordered by their relative path bytes. Symlinks
//! inside the plugin are included by their link target and are validated to stay inside the
//! plugin folder; escaping or unresolvable symlinks fail the digest and the install. `plugin.json`
//! is excluded, so the digest covers the payload and matches the manifest `checksum`. More than [`MAX_DIGEST_FILES`] files is an error instead of a
//! silent truncation, so a digest always covers the whole folder.
//!
//! `enabled` is set from the manifest `defaultEnabled` on every install and update, as the legacy
//! did; a disabled plugin keeps its folder and its `data/`, and removing it deletes both.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use ada_domain::{Plugin, PluginId};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{APP_VERSION, DIR, LOCK_FILE, LOCK_VERSION};

pub const MANIFEST_FILE: &str = Plugin::MANIFEST_FILE;
pub const DATA_DIR: &str = "data";
/// A folder with more regular files than this is refused instead of digested partially.
pub const MAX_DIGEST_FILES: usize = 20_000;

const DIR_MODE: u32 = 0o700;
const LOCK_MODE: u32 = 0o600;

/// A plugin as the store records it. The manifest is the validated one read at install time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstalledPlugin {
    pub id: PluginId,
    pub dir: PathBuf,
    /// SHA-256 over the payload, without `plugin.json`.
    pub digest: String,
    /// Epoch milliseconds, as the legacy `Date.now()`.
    pub installed_at: i64,
    pub enabled: bool,
    #[serde(default)]
    pub signed: bool,
    pub manifest: Plugin,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InstallOptions {
    /// The folder came from a signed registry artifact and its signature verified.
    pub signed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LockFile {
    version: u32,
    plugins: Vec<InstalledPlugin>,
}

/// Failures of the store. Every one names what could not be done; none panics on bad input.
#[derive(Debug, thiserror::Error)]
pub enum PluginStoreError {
    #[error("plugin folder {path} is missing or is not a directory")]
    SourceMissing { path: PathBuf },
    #[error("plugin manifest {path} could not be read: {source}")]
    ManifestIo {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("plugin manifest {path} is not valid JSON or has an unknown field: {source}")]
    ManifestJson {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("plugin manifest is invalid: {0}")]
    InvalidManifest(#[from] ada_domain::ValidationError),
    #[error("plugin checksum {declared} does not match the folder digest sha256:{actual}")]
    Checksum { declared: String, actual: String },
    #[error("plugin folder has more than {max} files; refusing a partial digest")]
    TooManyFiles { max: usize },
    #[error("plugin symlink {path} escapes the plugin folder or cannot be validated")]
    UnsafeSymlink { path: PathBuf },
    #[error("plugin {id} is not installed")]
    NotInstalled { id: String },
    #[error("plugin lock {path} is unreadable: {message}")]
    Lock { path: PathBuf, message: String },
    #[error("plugin store: {0}")]
    Io(#[from] io::Error),
}

/// The store rooted at one data directory.
#[derive(Debug, Clone)]
pub struct PluginStore {
    root: PathBuf,
    lock: PathBuf,
}

impl PluginStore {
    /// Opens (and creates, `0700`) `<data_dir>/plugins`.
    pub fn open(data_dir: &Path) -> Result<Self, PluginStoreError> {
        let root = data_dir.join(DIR);
        ensure_dir(&root)?;
        Ok(Self {
            lock: root.join(LOCK_FILE),
            root,
        })
    }

    /// The `<dataDir>/plugins` folder.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The installed folder of a plugin, whether or not it exists.
    pub fn folder(&self, id: &PluginId) -> PathBuf {
        self.root.join(id.as_str())
    }

    /// The plugin's private data folder.
    pub fn data_dir(&self, id: &PluginId) -> PathBuf {
        self.folder(id).join(DATA_DIR)
    }

    /// Installed plugins, by name then id (the legacy order).
    pub fn list(&self) -> Result<Vec<InstalledPlugin>, PluginStoreError> {
        let mut plugins = self.read()?;
        plugins.sort_by(|a, b| {
            a.manifest
                .name
                .to_lowercase()
                .cmp(&b.manifest.name.to_lowercase())
                .then_with(|| a.id.as_str().cmp(b.id.as_str()))
        });
        Ok(plugins)
    }

    pub fn get(&self, id: &PluginId) -> Result<Option<InstalledPlugin>, PluginStoreError> {
        Ok(self.read()?.into_iter().find(|plugin| &plugin.id == id))
    }

    /// The validated manifest, for the supervisor's transport and capabilities.
    pub fn manifest_of(&self, id: &PluginId) -> Result<Option<Plugin>, PluginStoreError> {
        Ok(self.get(id)?.map(|plugin| plugin.manifest))
    }

    /// Installs or upgrades from a folder that carries `plugin.json`.
    ///
    /// The manifest is validated against [`APP_VERSION`], the payload digest is compared to its
    /// `checksum` when present, the previous `data/` is carried over and `enabled` returns to the
    /// manifest `defaultEnabled`.
    pub fn install(
        &self,
        source: &Path,
        options: InstallOptions,
    ) -> Result<InstalledPlugin, PluginStoreError> {
        let metadata = fs::symlink_metadata(source).map_err(|_| PluginStoreError::SourceMissing {
            path: source.to_path_buf(),
        })?;
        if !metadata.is_dir() {
            return Err(PluginStoreError::SourceMissing {
                path: source.to_path_buf(),
            });
        }
        let manifest_path = source.join(MANIFEST_FILE);
        let raw = fs::read(&manifest_path).map_err(|source| PluginStoreError::ManifestIo {
            path: manifest_path.clone(),
            source,
        })?;
        let manifest: Plugin =
            serde_json::from_slice(&raw).map_err(|source| PluginStoreError::ManifestJson {
                path: manifest_path.clone(),
                source,
            })?;
        manifest.validate_for_app(APP_VERSION)?;

        let dest = self.folder(&manifest.id);
        let temp = self
            .root
            .join(format!(".install-{}-{}", manifest.id, uuid::Uuid::new_v4()));
        let _ = fs::remove_dir_all(&temp);
        let staged = (|| -> Result<InstalledPlugin, PluginStoreError> {
            copy_tree(source, source, &temp, true)?;
            let digest = digest_folder(&temp)?;
            if let Some(declared) = &manifest.checksum {
                let actual = format!("sha256:{digest}");
                if declared != &actual {
                    return Err(PluginStoreError::Checksum {
                        declared: declared.clone(),
                        actual: digest.clone(),
                    });
                }
            }
            carry_data(&dest, &temp)?;
            swap_into_place(&dest, &temp)?;
            let installed = InstalledPlugin {
                id: manifest.id.clone(),
                dir: dest.clone(),
                digest,
                installed_at: now_ms(),
                enabled: manifest.default_enabled,
                signed: options.signed,
                manifest,
            };
            let mut plugins = self.read()?;
            plugins.retain(|plugin| plugin.id != installed.id);
            plugins.push(installed.clone());
            self.write(&plugins)?;
            Ok(installed)
        })();
        if staged.is_err() {
            let _ = fs::remove_dir_all(&temp);
        }
        staged
    }

    /// Turns a plugin on or off. The folder and its data stay on disk.
    pub fn set_enabled(
        &self,
        id: &PluginId,
        enabled: bool,
    ) -> Result<InstalledPlugin, PluginStoreError> {
        let mut plugins = self.read()?;
        let found = plugins
            .iter_mut()
            .find(|plugin| &plugin.id == id)
            .ok_or_else(|| PluginStoreError::NotInstalled {
                id: id.as_str().to_owned(),
            })?;
        found.enabled = enabled;
        let updated = found.clone();
        self.write(&plugins)?;
        Ok(updated)
    }

    /// Deletes the folder, its `data/` and the lock entry. `Ok(false)` when it was not installed.
    pub fn remove(&self, id: &PluginId) -> Result<bool, PluginStoreError> {
        let plugins = self.read()?;
        let Some(found) = plugins.iter().find(|plugin| &plugin.id == id) else {
            return Ok(false);
        };
        match fs::remove_dir_all(&found.dir) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let kept: Vec<InstalledPlugin> = plugins
            .into_iter()
            .filter(|plugin| &plugin.id != id)
            .collect();
        self.write(&kept)?;
        Ok(true)
    }

    fn read(&self) -> Result<Vec<InstalledPlugin>, PluginStoreError> {
        let bytes = match fs::read(&self.lock) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let lock: LockFile =
            serde_json::from_slice(&bytes).map_err(|error| PluginStoreError::Lock {
                path: self.lock.clone(),
                message: error.to_string(),
            })?;
        if lock.version != LOCK_VERSION {
            return Err(PluginStoreError::Lock {
                path: self.lock.clone(),
                message: format!("version {} is not {LOCK_VERSION}", lock.version),
            });
        }
        let mut kept = Vec::with_capacity(lock.plugins.len());
        for mut plugin in lock.plugins {
            // The manifest is revalidated on every read: a hand-edited lock entry never reaches a
            // caller with a shape the loader would not accept.
            if plugin.manifest.validate().is_err() {
                continue;
            }
            // `dir` is derived, never trusted: a lock cannot aim `remove` outside the store.
            plugin.dir = self.folder(&plugin.id);
            if !plugin.dir.is_dir() {
                continue;
            }
            kept.push(plugin);
        }
        Ok(kept)
    }

    fn write(&self, plugins: &[InstalledPlugin]) -> Result<(), PluginStoreError> {
        let lock = LockFile {
            version: LOCK_VERSION,
            plugins: plugins.to_vec(),
        };
        let mut text = serde_json::to_vec_pretty(&lock).map_err(|error| PluginStoreError::Lock {
            path: self.lock.clone(),
            message: error.to_string(),
        })?;
        text.push(b'\n');
        let temp = self
            .root
            .join(format!(".plugins-{}.tmp", uuid::Uuid::new_v4()));
        write_file(&temp, &text, LOCK_MODE)?;
        fs::rename(&temp, &self.lock)?;
        Ok(())
    }
}

/// SHA-256 of the folder payload, without `plugin.json`, as 64 lowercase hex characters.
pub fn digest_folder(root: &Path) -> Result<String, PluginStoreError> {
    let mut files = Vec::new();
    collect_files(root, root, &mut files)?;
    files.sort_by(|a, b| path_bytes(a).cmp(&path_bytes(b)));
    let mut hasher = Sha256::new();
    for relative in &files {
        hasher.update(path_bytes(relative));
        hasher.update([0u8]);
        let path = root.join(relative);
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.file_type().is_symlink() {
            let target = fs::read_link(&path)?;
            hasher.update(b"link:");
            hasher.update(hex(&Sha256::digest(path_bytes(Path::new(&target)))).as_bytes());
        } else {
            let content = fs::read(&path)?;
            hasher.update(hex(&Sha256::digest(&content)).as_bytes());
        }
        hasher.update(b"\n");
    }
    Ok(hex(&hasher.finalize()))
}

/// A symlink inside a plugin folder may only point at a relative path that resolves inside the
/// canonical plugin root; absolute, dangling or escaping links fail validation.
fn validate_contained_symlink(root: &Path, path: &Path) -> Result<(), PluginStoreError> {
    let unsafe_link = || PluginStoreError::UnsafeSymlink {
        path: path.to_path_buf(),
    };
    let link = fs::read_link(path).map_err(|_| unsafe_link())?;
    if link.is_absolute()
        || link
            .components()
            .any(|c| matches!(c, std::path::Component::RootDir | std::path::Component::Prefix(_)))
    {
        return Err(unsafe_link());
    }
    let root = root.canonicalize().map_err(|_| unsafe_link())?;
    let resolved = path.canonicalize().map_err(|_| unsafe_link())?;
    if !resolved.starts_with(&root) {
        return Err(unsafe_link());
    }
    Ok(())
}

fn collect_files(
    root: &Path,
    dir: &Path,
    files: &mut Vec<PathBuf>,
) -> Result<(), PluginStoreError> {
    let entries = fs::read_dir(dir)?;
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)?;
        let relative = path
            .strip_prefix(root)
            .map_err(|_| PluginStoreError::Io(io::Error::other("path outside the folder")))?
            .to_path_buf();
        if metadata.is_dir() {
            collect_files(root, &path, files)?;
        } else if metadata.is_file() {
            if relative == Path::new(MANIFEST_FILE) {
                continue;
            }
            files.push(relative);
            if files.len() > MAX_DIGEST_FILES {
                return Err(PluginStoreError::TooManyFiles {
                    max: MAX_DIGEST_FILES,
                });
            }
        } else if metadata.file_type().is_symlink() {
            validate_contained_symlink(root, &path)?;
            if relative == Path::new(MANIFEST_FILE) {
                continue;
            }
            files.push(relative);
            if files.len() > MAX_DIGEST_FILES {
                return Err(PluginStoreError::TooManyFiles {
                    max: MAX_DIGEST_FILES,
                });
            }
        }
        // Special files are not read and not followed.
    }
    Ok(())
}

fn path_bytes(path: &Path) -> std::borrow::Cow<'_, [u8]> {
    crate::platform::fs::os_str_bytes(path.as_os_str())
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

/// Copies a folder into `to` (created `0700`). Symlinks are validated against `root` and copied
/// as symlinks only when they resolve inside the plugin; with `skip_git` the `.git` folder is
/// left out, as the legacy install did.
fn copy_tree(
    root: &Path,
    from: &Path,
    to: &Path,
    skip_git: bool,
) -> Result<(), PluginStoreError> {
    #[cfg(windows)]
    {
        return copy_tree_windows(root, from, to, skip_git);
    }
    #[cfg(not(windows))]
    {
        ensure_dir(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            let name = entry.file_name();
            if skip_git && name == ".git" {
                continue;
            }
            let source = entry.path();
            let target = to.join(&name);
            let metadata = fs::symlink_metadata(&source)?;
            let file_type = metadata.file_type();
            if file_type.is_symlink() {
                validate_contained_symlink(root, &source)?;
                let link = fs::read_link(&source)?;
                crate::platform::fs::create_symlink(&link, &target)?;
            } else if file_type.is_dir() {
                copy_tree(root, &source, &target, skip_git)?;
            } else if file_type.is_file() {
                fs::copy(&source, &target)?;
                set_mode(&target, crate::platform::fs::file_mode(&metadata) & 0o777)?;
            }
        }
        Ok(())
    }
}

#[cfg(windows)]
fn copy_tree_windows(
    root: &Path,
    from: &Path,
    to: &Path,
    skip_git: bool,
) -> Result<(), PluginStoreError> {
    crate::platform::fs::create_dir_all_private(to)?;
    let source = crate::platform::fs::ConfinedDir::open(from)?;
    let target = crate::platform::fs::ConfinedDir::open(to)?;
    copy_dir_entries_windows(root, from, &source, to, &target, skip_git)
}

#[cfg(windows)]
fn copy_dir_entries_windows(
    root: &Path,
    from_path: &Path,
    source: &crate::platform::fs::ConfinedDir,
    to_path: &Path,
    target: &crate::platform::fs::ConfinedDir,
    skip_git: bool,
) -> Result<(), PluginStoreError> {
    let mut names = source.list_dir(Path::new(""))?;
    names.sort();
    for name in names {
        if skip_git && name == ".git" {
            continue;
        }
        let source_path = from_path.join(&name);
        let target_path = to_path.join(&name);
        if let Ok(link) = std::fs::read_link(&source_path) {
            validate_contained_symlink(root, &source_path)?;
            let is_dir = std::fs::metadata(&source_path).is_ok_and(|meta| meta.is_dir());
            crate::platform::fs::create_symlink_typed(&link, &target_path, is_dir)?;
            continue;
        }
        match source.open_subdir(&name) {
            Ok(subdir) => {
                let target_subdir = target.ensure_subdir(&name)?;
                copy_dir_entries_windows(
                    root,
                    &source_path,
                    &subdir,
                    &target_path,
                    &target_subdir,
                    skip_git,
                )?;
            }
            Err(_) => {
                let mut file = source.open_read(Path::new(&name), false)?;
                let metadata = file.metadata()?;
                if !metadata.is_file() {
                    continue;
                }
                let mode = crate::platform::fs::file_mode(&metadata) & 0o777;
                let mut destination = target.open_write(Path::new(&name), true, true, mode)?;
                std::io::copy(&mut file, &mut destination)?;
                destination.sync_all()?;
                drop(destination);
                set_mode(&target_path, mode)?;
            }
        }
    }
    Ok(())
}

/// Moves the previous `data/` into the staged install, replacing any `data/` the source carried.
fn carry_data(dest: &Path, temp: &Path) -> Result<(), PluginStoreError> {
    let prior = dest.join(DATA_DIR);
    if !prior.is_dir() {
        return Ok(());
    }
    let staged = temp.join(DATA_DIR);
    match fs::remove_dir_all(&staged) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    copy_tree(&prior, &prior, &staged, false)
}

/// Replaces `dest` with `temp`. The old folder is restored if the swap fails.
fn swap_into_place(dest: &Path, temp: &Path) -> Result<(), PluginStoreError> {
    let previous = if dest.exists() {
        let old = dest.with_file_name(format!(
            ".old-{}-{}",
            dest.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("plugin"),
            uuid::Uuid::new_v4()
        ));
        fs::rename(dest, &old)?;
        Some(old)
    } else {
        None
    };
    match fs::rename(temp, dest) {
        Ok(()) => {
            if let Some(old) = previous {
                let _ = fs::remove_dir_all(old);
            }
            Ok(())
        }
        Err(error) => {
            if let Some(old) = previous {
                let _ = fs::rename(old, dest);
            }
            Err(error.into())
        }
    }
}

fn ensure_dir(path: &Path) -> Result<(), PluginStoreError> {
    fs::create_dir_all(path)?;
    set_mode(path, DIR_MODE)
}

fn set_mode(path: &Path, mode: u32) -> Result<(), PluginStoreError> {
    crate::platform::fs::set_file_mode(path, mode)?;
    Ok(())
}

fn write_file(path: &Path, bytes: &[u8], mode: u32) -> Result<(), PluginStoreError> {
    use std::io::Write;
    #[cfg(windows)]
    {
        let mut file = crate::platform::fs::create_new_private_file(path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        set_mode(path, mode)
    }
    #[cfg(not(windows))]
    {
        let mut file = crate::platform::fs::open_options_with_mode(mode)
            .write(true)
            .create_new(true)
            .open(path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        set_mode(path, mode)
    }
}

/// Epoch milliseconds. A clock before the epoch reads as `0`.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}
