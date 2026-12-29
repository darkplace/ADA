//! Native directory resolution per operating system.
//!
//! Ported/adapted from the directory conventions used by `storytold/craft-anything`
//! (`crates/platform/src/which.rs` usual folders and `crates/platform/src/lib.rs`), licensed
//! MIT OR Apache-2.0. Copyright Craft Anything contributors. Adapted for ADA so the
//! resolution is testable for every OS from a temporary directory.
//!
//! Coexistence with ADA's own data directory: this module models the native folders of the OS
//! (`home`, `cache`, `data` and `config`), such as `~/.local/share` or `Library/Application
//! Support` on macOS and `%APPDATA%`/`%LOCALAPPDATA%` on Windows. ADA's product data directory
//! is decided by `ada-store::paths` (Linux/macOS `~/.config/ADA`, Windows `%APPDATA%/ADA` with
//! USERPROFILE/HOME fallbacks); `Dirs::data` is the generic OS data base and is not ADA's data
//! directory, so callers must not derive it from here. `ada-store::paths` owns the override
//! precedence (`ADA_DATA_DIR`, `XDG_CONFIG_HOME`) and never requires `HOME` on Windows.

use std::ffi::OsString;
use std::path::PathBuf;

/// The operating system whose directory conventions are being resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetOs {
    Linux,
    MacOs,
    Windows,
    Other,
}

impl TargetOs {
    /// The OS this binary was compiled for.
    pub const fn current() -> Self {
        if cfg!(target_os = "linux") {
            Self::Linux
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(windows) {
            Self::Windows
        } else {
            Self::Other
        }
    }
}

/// The home, cache, data and config directories resolved for one OS.
///
/// These are generic native folders; ADA's own data folder is resolved in `ada-store::paths`
/// (see the module doc for the coexistence rule).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dirs {
    pub home: Option<PathBuf>,
    pub cache: Option<PathBuf>,
    pub data: Option<PathBuf>,
    pub config: Option<PathBuf>,
}

impl Dirs {
    /// Resolves all four directories from an environment lookup. Missing variables fall back to
    /// the native defaults of `os`; a missing home leaves variables that depend on it unresolved.
    pub fn resolve(
        os: TargetOs,
        env: impl Fn(&str) -> Option<OsString>,
    ) -> Self {
        let nonempty = |key: &str| {
            env(key)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        };
        let home = match os {
            TargetOs::Windows => nonempty("USERPROFILE").or_else(|| nonempty("HOME")),
            TargetOs::Linux | TargetOs::MacOs | TargetOs::Other => {
                nonempty("HOME").or_else(|| nonempty("USERPROFILE"))
            }
        };
        let (cache, data, config) = match os {
            TargetOs::Windows => {
                let local = nonempty("LOCALAPPDATA").or_else(|| {
                    home.as_ref().map(|home| home.join("AppData").join("Local"))
                });
                let roaming = nonempty("APPDATA").or_else(|| {
                    home.as_ref()
                        .map(|home| home.join("AppData").join("Roaming"))
                });
                (local, roaming.clone(), roaming)
            }
            TargetOs::MacOs => {
                let library = home.as_ref().map(|home| home.join("Library"));
                (
                    library.as_ref().map(|library| library.join("Caches")),
                    library
                        .as_ref()
                        .map(|library| library.join("Application Support")),
                    library
                        .as_ref()
                        .map(|library| library.join("Application Support")),
                )
            }
            TargetOs::Linux | TargetOs::Other => {
                let cache = nonempty("XDG_CACHE_HOME").or_else(|| {
                    home.as_ref().map(|home| home.join(".cache"))
                });
                let data = nonempty("XDG_DATA_HOME").or_else(|| {
                    home.as_ref().map(|home| home.join(".local").join("share"))
                });
                let config = nonempty("XDG_CONFIG_HOME").or_else(|| {
                    home.as_ref().map(|home| home.join(".config"))
                });
                (cache, data, config)
            }
        };
        Self {
            home,
            cache,
            data,
            config,
        }
    }

    /// The directories of this machine.
    pub fn here() -> Self {
        Self::resolve(TargetOs::current(), |key| std::env::var_os(key))
    }
}

/// The home directory of this machine, if the environment names one.
pub fn home_dir() -> Option<PathBuf> {
    Dirs::here().home
}

/// The cache directory of this machine.
pub fn cache_dir() -> Option<PathBuf> {
    Dirs::here().cache
}

/// The data directory of this machine (not ADA's own data directory override).
pub fn data_dir() -> Option<PathBuf> {
    Dirs::here().data
}

/// The configuration directory of this machine.
pub fn config_dir() -> Option<PathBuf> {
    Dirs::here().config
}

