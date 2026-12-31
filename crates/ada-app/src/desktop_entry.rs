//! Linux AppImage desktop integration.
//!
//! An AppImage does not register itself, so ADA placed in `~/Applications` never appeared in the
//! desktop menu. When the process is verified to run from an AppImage on Linux (`APPIMAGE` names
//! an absolute existing file, `APPDIR` is an absolute existing directory, and the current
//! executable canonicalizes inside `APPDIR`), the user desktop entry `dev.ada.views.desktop` and
//! the hicolor icon are written or updated so the entry points at the current AppImage path.
//! Ordinary installations (`/usr`, `~/.local/opt/ada`) and children of another AppImage inherit a
//! foreign `APPIMAGE`/`APPDIR` that does not contain their executable and are left untouched.
//!
//! Both files are written only when their bytes differ, through a sibling temporary file and a
//! rename, and made world-readable (`0644`). Failures are returned to the caller; startup logs
//! them as `ADA: desktop entry: ...` and continues.
//!
//! `--install-desktop` performs the same integration without opening a window and exits non-zero
//! with one stderr line when the process is not running from an AppImage.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Reverse-DNS application id, shared with the window (`StartupWMClass`) and tray.
pub const APP_ID: &str = "dev.ada.views";
/// File name of the user desktop entry.
pub const DESKTOP_FILE: &str = "dev.ada.views.desktop";
/// File name of the user hicolor icon.
pub const ICON_FILE: &str = "dev.ada.views.png";

/// The bundled application icon, embedded at build time from the repository asset.
#[cfg(target_os = "linux")]
const APPIMAGE_ICON: &[u8] = include_bytes!("../../../views/assets/identity/app-icon.png");

/// What [`integrate_at`] wrote or found already current.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub appimage: PathBuf,
    pub desktop: PathBuf,
    pub icon: PathBuf,
    pub desktop_changed: bool,
    pub icon_changed: bool,
}

/// Escapes a value for a FreeDesktop string-typed key (`\`, line breaks and tab).
pub fn desktop_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(ch),
        }
    }
    out
}

/// One quoted `Exec` argument: `%` field codes doubled, then Exec quoting for `"`, `` ` ``, `$`
/// and `\`, and finally desktop-entry string escaping (which doubles the quoting backslashes).
pub fn exec_argument(value: &str) -> String {
    let mut quoted = String::with_capacity(value.len() + 2);
    quoted.push('"');
    for ch in value.chars() {
        match ch {
            '%' => quoted.push_str("%%"),
            '\\' | '"' | '`' | '$' => {
                quoted.push('\\');
                quoted.push(ch);
            }
            _ => quoted.push(ch),
        }
    }
    quoted.push('"');
    desktop_string(&quoted)
}

/// The desktop entry content for one AppImage and one absolute icon path.
pub fn desktop_entry(appimage: &str, icon: &str) -> String {
    let exec = exec_argument(appimage);
    let icon = desktop_string(icon);
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=ADA\n\
         Exec={exec}\n\
         Icon={icon}\n\
         StartupWMClass={APP_ID}\n\
         Terminal=false\n\
         Categories=Utility;\n\
         Actions=Open;Quit;\n\
         \n\
         [Desktop Action Open]\n\
         Name=Open ADA\n\
         Exec={exec} --open\n\
         \n\
         [Desktop Action Quit]\n\
         Name=Quit ADA\n\
         Exec={exec} --quit\n"
    )
}

/// `APPIMAGE` as an absolute path to an existing regular file, verified against an `APPDIR`
/// absolute existing directory that contains `current_exe` after canonicalization. Anything else
/// is not an AppImage launch of this process: missing, empty, relative or non-matching values and
/// canonicalization errors fail closed.
pub fn appimage_path_with(
    env: impl Fn(&str) -> Option<OsString>,
    current_exe: Option<&Path>,
) -> Option<PathBuf> {
    let value = env("APPIMAGE").filter(|value| !value.is_empty())?;
    let appimage = PathBuf::from(value);
    if !appimage.is_absolute() || !appimage.is_file() {
        return None;
    }
    let appdir_value = env("APPDIR").filter(|value| !value.is_empty())?;
    let appdir = PathBuf::from(appdir_value);
    if !appdir.is_absolute() || !appdir.is_dir() {
        return None;
    }
    let exe = current_exe?.canonicalize().ok()?;
    let appdir = appdir.canonicalize().ok()?;
    exe.starts_with(&appdir).then_some(appimage)
}

/// [`appimage_path_with`] against the process environment and current executable.
pub fn appimage_path() -> Option<PathBuf> {
    let current_exe = std::env::current_exe().ok();
    appimage_path_with(|key| std::env::var_os(key), current_exe.as_deref())
}

/// The user data root: `XDG_DATA_HOME` when set and non-empty, else `~/.local/share`.
pub fn data_root_with(env: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let nonempty = |key: &str| {
        env(key)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    nonempty("XDG_DATA_HOME").or_else(|| {
        nonempty("HOME").map(|home| home.join(".local").join("share"))
    })
}

/// `<data>/applications/dev.ada.views.desktop`.
pub fn desktop_path(data_root: &Path) -> PathBuf {
    data_root.join("applications").join(DESKTOP_FILE)
}

/// `<data>/icons/hicolor/256x256/apps/dev.ada.views.png`.
pub fn icon_path(data_root: &Path) -> PathBuf {
    data_root
        .join("icons")
        .join("hicolor")
        .join("256x256")
        .join("apps")
        .join(ICON_FILE)
}

/// Writes `bytes` to `path` only when they differ from the current content (including a missing
/// file), atomically and with `0644` permissions. Returns whether a write happened.
fn write_if_changed(path: &Path, bytes: &[u8]) -> Result<bool, String> {
    match std::fs::read(path) {
        Ok(existing) if existing == bytes => return Ok(false),
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("cannot read {}: {error}", path.display())),
    }
    crate::platform::fs::write_atomic(path, bytes)
        .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    set_readable(path)?;
    Ok(true)
}

#[cfg(unix)]
fn set_readable(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644))
        .map_err(|error| format!("cannot set permissions on {}: {error}", path.display()))
}

#[cfg(not(unix))]
fn set_readable(_path: &Path) -> Result<(), String> {
    Ok(())
}

/// Writes (or updates) the icon and desktop entry for `appimage` with the bundled icon,
/// resolving the user data root from the process environment (`XDG_DATA_HOME` or `HOME`).
#[cfg(target_os = "linux")]
pub fn integrate_appimage(appimage: &Path) -> Result<Report, String> {
    let data_root = data_root_with(|key| std::env::var_os(key)).ok_or_else(|| {
        "cannot resolve the user data directory (set XDG_DATA_HOME or HOME)".to_owned()
    })?;
    integrate_at(appimage, &data_root, APPIMAGE_ICON)
}

/// Writes (or updates) the icon and desktop entry under `data_root` for `appimage`. Other
/// desktop or icon files are never touched.
pub fn integrate_at(appimage: &Path, data_root: &Path, icon: &[u8]) -> Result<Report, String> {
    let appimage_text = appimage
        .to_str()
        .ok_or_else(|| format!("APPIMAGE path is not valid UTF-8: {}", appimage.display()))?;
    let icon_file = icon_path(data_root);
    let icon_text = icon_file
        .to_str()
        .ok_or_else(|| format!("icon path is not valid UTF-8: {}", icon_file.display()))?;
    let desktop_file = desktop_path(data_root);
    let content = desktop_entry(appimage_text, icon_text);
    let icon_changed = write_if_changed(&icon_file, icon)?;
    let desktop_changed = write_if_changed(&desktop_file, content.as_bytes())?;
    Ok(Report {
        appimage: appimage.to_path_buf(),
        desktop: desktop_file,
        icon: icon_file,
        desktop_changed,
        icon_changed,
    })
}

/// Integration for one environment and current executable; fails without writing anything when
/// detection rejects the launch.
#[cfg(target_os = "linux")]
fn integrate_current_with(
    env: impl Fn(&str) -> Option<OsString>,
    current_exe: Option<&Path>,
    icon: &[u8],
) -> Result<Report, String> {
    let appimage = appimage_path_with(&env, current_exe).ok_or_else(|| {
        "not running from an AppImage (APPIMAGE/APPDIR do not match the running executable)"
            .to_owned()
    })?;
    let data_root = data_root_with(&env).ok_or_else(|| {
        "cannot resolve the user data directory (set XDG_DATA_HOME or HOME)".to_owned()
    })?;
    integrate_at(&appimage, &data_root, icon)
}

/// Performs the integration for the current process on Linux.
///
/// Outside Linux, or when the process is not a verified AppImage launch, nothing is done and an
/// explanatory error is returned.
pub fn integrate_current() -> Result<Report, String> {
    #[cfg(not(target_os = "linux"))]
    {
        Err("desktop integration is only available on Linux".to_owned())
    }
    #[cfg(target_os = "linux")]
    {
        let current_exe = std::env::current_exe().ok();
        integrate_current_with(
            |key| std::env::var_os(key),
            current_exe.as_deref(),
            APPIMAGE_ICON,
        )
    }
}

/// Startup hook: on Linux, when running from an AppImage, registers the desktop entry and icon.
/// Non-AppImage launches do nothing; failures are logged and never stop startup.
pub fn integrate_on_startup() {
    #[cfg(not(target_os = "linux"))]
    {
        return;
    }
    #[cfg(target_os = "linux")]
    {
        if appimage_path().is_none() {
            return;
        }
        if let Err(error) = integrate_current() {
            eprintln!("ADA: desktop entry: {error}");
        }
    }
}
