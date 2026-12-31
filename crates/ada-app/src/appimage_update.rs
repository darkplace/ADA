//! Linux AppImage self-update.
//!
//! When ADA runs from a verified Linux AppImage (`crate::desktop_entry::appimage_path`) and the
//! machine architecture is supported (`x86_64` or `aarch64`), the views can query
//! `ada.update.appimage` for `{ available, path }` and call `ada.update.appimage.install` with the
//! update's release archive URL `{ url }`.
//!
//! The install handler accepts only `https://github.com/darkplace/ADA/releases/download/...`
//! asset URLs, derives the release base by dropping the last path segment, downloads
//! `SHA256SUMS` and `ADA-<arch>.AppImage` over HTTPS (ureq with rustls), streams the AppImage to a
//! sibling temporary file while reporting `ada.update.appimage.progress` events, and verifies its
//! SHA-256 against the matching `SHA256SUMS` line. Only then it marks the file executable, fsyncs
//! it, atomically renames it onto `<dir>/ADA-<arch>.AppImage`, removes the previous running
//! `ADA-*.AppImage` when it differs, rewrites the desktop entry, and asks the shell to restart into
//! the new AppImage. Every failure before the rename removes the temporary file and leaves the
//! running AppImage untouched. Network work runs on a worker thread so the NSH engine thread never
//! waits for a download.
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Host call/post name: `{ available, path }` for the running AppImage.
pub const AVAILABLE: &str = "ada.update.appimage";
/// Host call name: install and restart from a release archive URL `{ url }`.
pub const INSTALL: &str = "ada.update.appimage.install";
/// Host event sent to the calling view while the AppImage downloads.
pub const PROGRESS: &str = "ada.update.appimage.progress";
/// Prefix every accepted update URL must carry.
pub const RELEASE_DOWNLOAD_PREFIX: &str =
    "https://github.com/darkplace/ADA/releases/download/";
/// The release checksum list.
pub const SUMS_FILE: &str = "SHA256SUMS";

const MAX_SUMS_BYTES: u64 = 2 * 1024 * 1024;
const HTTP_TIMEOUT: Duration = Duration::from_secs(600);
const MAX_REDIRECTS: u32 = 5;
const PROGRESS_STEP: u64 = 1024 * 1024;

/// `ada.update.appimage.install` data.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallRequest {
    pub url: String,
}

/// Maps the Rust target architecture name to the AppImage asset architecture, or `None` when
/// this platform has no AppImage asset.
pub fn supported_arch(arch: &str) -> Option<&'static str> {
    match arch {
        "x86_64" => Some("x86_64"),
        "aarch64" => Some("aarch64"),
        _ => None,
    }
}

/// The stable AppImage asset name for `arch`, `ADA-<arch>.AppImage`.
pub fn appimage_name(arch: &str) -> Option<String> {
    supported_arch(arch).map(|arch| format!("ADA-{arch}.AppImage"))
}

/// The absolute path to install the updated AppImage at, beside the running AppImage.
pub fn target_path(current: &Path, arch: &str) -> Result<PathBuf, String> {
    let name = appimage_name(arch)
        .ok_or_else(|| format!("architecture {arch} has no Linux AppImage asset"))?;
    let dir = current
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .ok_or_else(|| {
            format!(
                "the running AppImage {} has no parent directory",
                current.display()
            )
        })?;
    Ok(dir.join(name))
}

/// Validates the release archive URL and returns the release base URL with its last path segment
/// removed (`.../releases/download/<tag>`).
pub fn release_base(url: &str) -> Result<String, String> {
    let link = url.trim();
    if link.is_empty() {
        return Err("The update URL is empty.".to_owned());
    }
    if link
        .chars()
        .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err("The update URL contains whitespace or control characters.".to_owned());
    }
    let prefix = RELEASE_DOWNLOAD_PREFIX;
    if !link.starts_with(prefix) {
        return if link
            .get(.."https://".len())
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://"))
        {
            Err("The update URL is not a GitHub release asset of darkplace/ADA.".to_owned())
        } else {
            Err("Only https update URLs are supported.".to_owned())
        };
    }
    let rest = &link[prefix.len()..];
    if rest.is_empty() {
        return Err("The update URL has no release asset.".to_owned());
    }
    if rest.contains(['?', '#']) {
        return Err("The update URL must not carry a query or fragment.".to_owned());
    }
    let Some(index) = rest.rfind('/') else {
        return Err("The update URL has no release asset.".to_owned());
    };
    let tag = &rest[..index];
    let asset = &rest[index + 1..];
    if tag.is_empty() || asset.is_empty() {
        return Err("The update URL has no release asset.".to_owned());
    }
    Ok(format!("{prefix}{tag}"))
}

/// Strips the binary-mode `*` marker and any directory components from a SHA256SUMS filename.
fn normalized_filename(raw: &str) -> &str {
    let raw = raw.strip_prefix('*').unwrap_or(raw);
    raw.rsplit(['/', '\\']).next().unwrap_or(raw)
}

/// Returns the lowercase SHA-256 listed for `filename` in a `SHA256SUMS` document, or `None` when
/// no valid line names it.
pub fn parse_sha256sums(text: &str, filename: &str) -> Option<String> {
    let wanted = normalized_filename(filename.trim());
    for line in text.lines() {
        let mut tokens = line.split_whitespace();
        let Some(hash) = tokens.next() else {
            continue;
        };
        let hash = hash.strip_prefix('*').unwrap_or(hash);
        if hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            continue;
        }
        let Some(name) = tokens.next() else {
            continue;
        };
        if tokens.next().is_some() {
            continue;
        }
        if normalized_filename(name) == wanted {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

/// Whether the running AppImage at `previous` should be removed after installing at `target`:
/// only when the paths differ and the old file has an ADA AppImage name (`ADA-*.AppImage`).
pub fn should_remove_previous(previous: &Path, target: &Path) -> bool {
    if previous == target {
        return false;
    }
    let Some(name) = previous.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    name.starts_with("ADA-") && name.ends_with(".AppImage")
}

/// The running AppImage and supported architecture, when this is a verified Linux AppImage
/// launch on an architecture with an AppImage asset.
#[cfg(target_os = "linux")]
pub fn detected() -> Option<(PathBuf, &'static str)> {
    let arch = supported_arch(std::env::consts::ARCH)?;
    let path = crate::desktop_entry::appimage_path()?;
    Some((path, arch))
}

#[cfg(not(target_os = "linux"))]
pub fn detected() -> Option<(PathBuf, &'static str)> {
    None
}

/// The `ada.update.appimage` reply payload.
pub fn availability() -> Value {
    match detected() {
        Some((path, _)) => json!({
            "available": true,
            "path": path.to_string_lossy(),
        }),
        None => json!({
            "available": false,
            "path": Value::Null,
        }),
    }
}

fn http_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(MAX_REDIRECTS)
        .timeout_global(Some(HTTP_TIMEOUT))
        .build()
        .into()
}

fn download_error(url: &str, error: ureq::Error) -> String {
    match error {
        ureq::Error::Timeout(_) => {
            format!("{url} did not answer within {} s", HTTP_TIMEOUT.as_secs())
        }
        other => format!("Cannot download {url}: {other}"),
    }
}

fn read_limited(reader: &mut impl Read, max: u64) -> std::io::Result<Vec<u8>> {
    let mut kept = Vec::new();
    let mut buffer = [0u8; 16 * 1024];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                if kept.len() as u64 + read as u64 > max {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        format!("the answer is larger than {max} bytes"),
                    ));
                }
                kept.extend_from_slice(&buffer[..read]);
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(kept)
}

fn download_text(url: &str, max: u64) -> Result<String, String> {
    let response = http_agent()
        .get(url)
        .header("Accept", "text/plain")
        .call()
        .map_err(|error| download_error(url, error))?;
    let status = response.status().as_u16();
    if status != 200 {
        return Err(format!("{url} answered HTTP {status}."));
    }
    let mut reader = response.into_body().into_reader();
    let bytes = read_limited(&mut reader, max)
        .map_err(|error| format!("Cannot read {url}: {error}"))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Parses `ada.update.appimage.install` data and returns the requested release URL.
pub fn request_url(data: &Value) -> Result<String, String> {
    let request: InstallRequest = serde_json::from_value(data.clone())
        .map_err(|error| format!("Malformed appimage update request: {error}"))?;
    Ok(request.url)
}

/// Installs the update described by `ada.update.appimage.install` data and returns the new
/// AppImage path. `progress` receives `(received, total)` while the AppImage streams.
#[cfg(target_os = "linux")]
pub fn install_from_data(
    data: &Value,
    progress: &dyn Fn(u64, Option<u64>),
) -> Result<PathBuf, String> {
    let url = request_url(data)?;
    let base = release_base(&url)?;
    let (current, arch) = detected()
        .ok_or_else(|| "ADA is not running from a supported Linux AppImage.".to_owned())?;
    let name = appimage_name(arch)
        .ok_or_else(|| format!("architecture {arch} has no Linux AppImage asset"))?;
    let target = target_path(&current, arch)?;
    let dir = target
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .ok_or_else(|| {
            format!(
                "the target AppImage {} has no parent directory",
                target.display()
            )
        })?
        .to_path_buf();

    let sums_url = format!("{base}/{SUMS_FILE}");
    let sums = download_text(&sums_url, MAX_SUMS_BYTES)?;
    let expected = parse_sha256sums(&sums, &name).ok_or_else(|| {
        format!("{SUMS_FILE} does not list {name}; nothing was installed.")
    })?;

    let asset_url = format!("{base}/{name}");
    let mut temp = tempfile::Builder::new()
        .prefix(".ada-appimage-update-")
        .suffix(".tmp")
        .tempfile_in(&dir)
        .map_err(|error| {
            format!(
                "Cannot create a temporary file in {}: {error}",
                dir.display()
            )
        })?;
    let response = http_agent()
        .get(&asset_url)
        .header("Accept", "application/octet-stream")
        .call()
        .map_err(|error| download_error(&asset_url, error))?;
    let status = response.status().as_u16();
    if status != 200 {
        return Err(format!("{asset_url} answered HTTP {status}."));
    }
    let total = response
        .headers()
        .get("content-length")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok());
    progress(0, total);
    let mut reader = response.into_body().into_reader();
    let mut hasher = Sha256::new();
    let mut received = 0u64;
    let mut reported = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => {
                return Err(format!("Cannot download {asset_url}: {error}; nothing was installed."))
            }
        };
        temp.as_file_mut()
            .write_all(&buffer[..read])
            .map_err(|error| {
                format!(
                    "Cannot write {}: {error}; nothing was installed.",
                    temp.path().display()
                )
            })?;
        hasher.update(&buffer[..read]);
        received += read as u64;
        if received - reported >= PROGRESS_STEP {
            reported = received;
            progress(received, total);
        }
    }
    if reported != received {
        progress(received, total);
    }
    let actual = hex_lower(&hasher.finalize());
    if !actual.eq_ignore_ascii_case(&expected) {
        return Err(format!(
            "SHA-256 mismatch for {name}: expected {expected}, downloaded {actual}; nothing was installed."
        ));
    }
    temp.as_file_mut().sync_all().map_err(|error| {
        format!(
            "Cannot flush {}: {error}; nothing was installed.",
            temp.path().display()
        )
    })?;
    crate::platform::fs::set_executable_mode(temp.path()).map_err(|error| {
        format!(
            "Cannot make {} executable: {error}; nothing was installed.",
            temp.path().display()
        )
    })?;
    temp.as_file_mut().sync_all().map_err(|error| {
        format!(
            "Cannot flush {}: {error}; nothing was installed.",
            temp.path().display()
        )
    })?;
    match temp.persist(&target) {
        Ok(_) => {}
        Err(error) => {
            let message = format!(
                "Cannot replace {}: {}; the current AppImage was left untouched.",
                target.display(),
                error.error
            );
            let _ = error.file.close();
            return Err(message);
        }
    }
    if let Ok(dir_file) = std::fs::File::open(&dir) {
        let _ = dir_file.sync_all();
    }
    if should_remove_previous(&current, &target) {
        match std::fs::remove_file(&current) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => eprintln!(
                "ADA: appimage update: cannot remove previous {}: {error}",
                current.display()
            ),
        }
    }
    crate::desktop_entry::integrate_appimage(&target)
        .map_err(|error| format!("Cannot update the desktop entry: {error}"))?;
    Ok(target)
}

#[cfg(not(target_os = "linux"))]
pub fn install_from_data(
    _data: &Value,
    _progress: &dyn Fn(u64, Option<u64>),
) -> Result<PathBuf, String> {
    Err("AppImage updates are only available on Linux.".to_owned())
}

/// Answers `ada.update.appimage` on a worker thread. Posts are tolerated and ignored.
pub fn spawn_availability(call: nsh_engine::HostCall) {
    let spawned = std::thread::Builder::new()
        .name("ada-appimage-availability".into())
        .spawn(move || {
            call.resolve(availability());
        });
    if let Err(error) = spawned {
        eprintln!("ADA: cannot start the AppImage availability check: {error}");
    }
}

/// Runs `ada.update.appimage.install` on a worker thread: downloads and installs, answers the call
/// (`{ "ok": true }` or a readable rejection), and reports the installed path so the shell can
/// restart.
pub fn spawn_install(
    call: nsh_engine::HostCall,
    on_installed: impl FnOnce(PathBuf) + Send + 'static,
) {
    let sender = call.sender();
    let data = call.data().clone();
    let reply = call.into_reply();
    let spawned = std::thread::Builder::new()
        .name("ada-appimage-install".into())
        .spawn(move || {
            let progress = |received: u64, total: Option<u64>| {
                let _ = sender.send(
                    PROGRESS,
                    json!({
                        "phase": "downloading",
                        "received": received,
                        "total": total,
                    }),
                );
            };
            match install_from_data(&data, &progress) {
                Ok(target) => {
                    if let Some(reply) = reply {
                        reply.resolve(json!({ "ok": true }));
                    }
                    on_installed(target);
                }
                Err(error) => {
                    eprintln!("ADA: appimage self-update rejected: {error}");
                    if let Some(reply) = reply {
                        reply.reject(error);
                    }
                }
            }
        });
    if let Err(error) = spawned {
        eprintln!("ADA: cannot start the AppImage self-update: {error}");
    }
}

/// Starts the updated AppImage detached from this process, with `APPIMAGE`, `APPDIR` and `OWD`
/// removed from its environment.
pub fn spawn_updated(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        use std::process::{Command, Stdio};
        let mut command = Command::new(path);
        command
            .env_remove("APPIMAGE")
            .env_remove("APPDIR")
            .env_remove("OWD")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        crate::platform::process::set_new_process_group(&mut command);
        command
            .spawn()
            .map(drop)
            .map_err(|error| format!("cannot start {}: {error}", path.display()))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = path;
        Err("AppImage updates are only available on Linux.".to_owned())
    }
}
