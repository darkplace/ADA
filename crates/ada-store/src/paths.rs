use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

/// Why the data directory could not be chosen from the environment.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DataDirError {
    /// No data directory base was set (`ADA_DATA_DIR`, `XDG_CONFIG_HOME`, `APPDATA`,
    /// `USERPROFILE` and `HOME` were all absent or empty).
    #[error("no data directory base is set; set ADA_DATA_DIR, XDG_CONFIG_HOME, APPDATA, USERPROFILE or HOME")]
    HomeMissing,
}

/// The operating system whose data-directory convention is applied.
///
/// Kept independent from `ada-app` so `ada-store` stays free of UI/platform dependencies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathOs {
    Linux,
    MacOs,
    Windows,
    Other,
}

impl PathOs {
    /// The OS this binary was compiled for.
    pub const fn current() -> Self {
        if cfg!(target_os = "linux") {
            Self::Linux
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else {
            Self::Other
        }
    }
}

/// Resolves the ADA data directory for an explicit OS and environment values.
///
/// The rule is:
///
/// 1. `ADA_DATA_DIR` when it is set to a non-empty value. This is the override used by the
///    example batch and by the legacy terminal UI (`ADA_DATA_DIR`).
/// 2. Otherwise `$XDG_CONFIG_HOME/ADA` when `XDG_CONFIG_HOME` is set and non-empty.
/// 3. On Linux, macOS and other Unix: `$HOME/.config/ADA`. This is the canonical path chosen by
///    this implementation; existing installations are not migrated.
/// 4. On Windows: `%APPDATA%/ADA`, then `%USERPROFILE%/AppData/Roaming/ADA`, then
///    `%HOME%/.config/ADA`. A missing `HOME` is never an error when `APPDATA` or
///    `USERPROFILE` provides a base.
/// 5. If no base exists, [`DataDirError::HomeMissing`].
///
/// An empty variable is treated as unset. Values are not trimmed and `~` is not expanded:
/// a path that is only spaces is still honoured, and a relative `ADA_DATA_DIR` is returned
/// unchanged. This function does not read the filesystem and does not create the directory.
///
/// Step 2 and the Unix step are Electron's Linux `userData` for the product name `ADA`
/// (`XDG_CONFIG_HOME` or `~/.config`, then `ADA`). The legacy one-release alias
/// `HFR_DATA_DIR` is not consulted. The pre-rename folder `Harness for REA` is not migrated.
pub fn resolve_data_dir_for(
    os: PathOs,
    ada_data_dir: Option<&OsStr>,
    xdg_config_home: Option<&OsStr>,
    appdata: Option<&OsStr>,
    home: Option<&OsStr>,
    userprofile: Option<&OsStr>,
) -> Result<PathBuf, DataDirError> {
    if let Some(path) = nonempty(ada_data_dir) {
        return Ok(PathBuf::from(path));
    }
    if let Some(xdg) = nonempty(xdg_config_home) {
        return Ok(PathBuf::from(xdg).join("ADA"));
    }
    match os {
        PathOs::Windows => {
            if let Some(appdata) = nonempty(appdata) {
                return Ok(PathBuf::from(appdata).join("ADA"));
            }
            if let Some(profile) = nonempty(userprofile) {
                return Ok(PathBuf::from(profile)
                    .join("AppData")
                    .join("Roaming")
                    .join("ADA"));
            }
            if let Some(home) = nonempty(home) {
                return Ok(PathBuf::from(home).join(".config").join("ADA"));
            }
            Err(DataDirError::HomeMissing)
        }
        PathOs::Linux | PathOs::MacOs | PathOs::Other => {
            let Some(home) = nonempty(home) else {
                return Err(DataDirError::HomeMissing);
            };
            Ok(PathBuf::from(home).join(".config").join("ADA"))
        }
    }
}

/// [`resolve_data_dir_for`] against the process environment for the current OS.
///
/// This does not create the directory. Callers that open the database do that themselves.
pub fn data_dir_from_env() -> Result<PathBuf, DataDirError> {
    data_dir_from_lookup(PathOs::current(), |key| std::env::var_os(key))
}

/// Reads the data-base variables through `env` and applies [`resolve_data_dir_for`] for `os`.
///
/// Shared by callers that simulate an OS (detection) without duplicating the variable precedence.
pub fn data_dir_from_lookup(
    os: PathOs,
    env: impl Fn(&str) -> Option<OsString>,
) -> Result<PathBuf, DataDirError> {
    let ada_data_dir = env("ADA_DATA_DIR");
    let xdg_config_home = env("XDG_CONFIG_HOME");
    let appdata = env("APPDATA");
    let home = env("HOME");
    let userprofile = env("USERPROFILE");
    resolve_data_dir_for(
        os,
        ada_data_dir.as_deref(),
        xdg_config_home.as_deref(),
        appdata.as_deref(),
        home.as_deref(),
        userprofile.as_deref(),
    )
}

/// Resolves the ADA data directory using the current OS convention.
///
/// Kept with its original three-argument shape for callers that only have the Unix variables;
/// on Windows it applies the current OS rule without `APPDATA`/`USERPROFILE`. Prefer
/// [`resolve_data_dir_for`] or [`data_dir_from_lookup`] when the OS or those variables matter.
pub fn resolve_data_dir(
    ada_data_dir: Option<&OsStr>,
    xdg_config_home: Option<&OsStr>,
    home: Option<&OsStr>,
) -> Result<PathBuf, DataDirError> {
    resolve_data_dir_for(
        PathOs::current(),
        ada_data_dir,
        xdg_config_home,
        None,
        home,
        None,
    )
}

fn nonempty(value: Option<&OsStr>) -> Option<&OsStr> {
    value.filter(|value| !value.is_empty())
}

