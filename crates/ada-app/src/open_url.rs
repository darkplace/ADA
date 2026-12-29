//! Opening a web link with the system's browser. The views post `ada.shell.openUrl` with `{ url }`;
//! the shell answers with the `ada.shell.opened` host event, `{ action, ok, url, error? }`, where
//! `url` is what the post carried and `action` is the name of the post that was answered.
//!
//! Only `https` is opened: the same scheme the views' own `openUrl` capability grants
//! (`views/nsh.json`, `capabilities.openUrl.schemes`). A link the orchestrator wrote is untrusted
//! input, so `http`, `file:`, `javascript:`, `mailto:` and any handler-registered scheme are refused
//! before anything is launched, and a link with credentials in its authority is refused too. The
//! opener is spawned without a shell and is not waited for, so the event thread never blocks.
//!
//! Like [`crate::fs_open`] this is not a write: it never touches the snapshot revision.
use std::{
    collections::BTreeMap,
    ffi::OsString,
    io,
    process::Command,
    sync::Mutex,
};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::fs_open::Platform;

/// The post the views send, and the host event that answers it.
pub const OPEN_URL: &str = "ada.shell.openUrl";
pub const REPLY: &str = "ada.shell.opened";

/// The one scheme this host opens, matching `capabilities.openUrl` in `views/nsh.json`.
pub const SCHEMES: [&str; 1] = ["https"];

/// The post, for the registration in the NSH host.
pub const COMMANDS: [&str; 1] = [OPEN_URL];

/// A link longer than this is refused rather than handed to a browser.
const MAX_URL_CHARS: usize = 2048;

/// `ada.shell.openUrl` data.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub url: String,
}

/// Why a link did not reach the browser.
#[derive(Debug, thiserror::Error)]
pub enum OpenUrlError {
    #[error("Malformed request: {0}")]
    Malformed(String),
    #[error("The link is empty.")]
    Empty,
    #[error("The link is longer than {MAX_URL_CHARS} characters.")]
    TooLong,
    #[error("Only https links can be opened.")]
    Scheme,
    #[error("The link is not a well-formed https URL.")]
    Invalid,
    #[error("Cannot launch the browser: {source}")]
    Launch { source: io::Error },
}

/// The link as it will be handed to the browser, after the scheme and the authority are checked.
///
/// An IPv6 literal (`https://[::1]/`) carries colons in its authority and is refused with the rest
/// of the malformed links: no page the orchestrator cites needs one.
pub fn validate(url: &str) -> Result<&str, OpenUrlError> {
    let link = url.trim();
    if link.is_empty() {
        return Err(OpenUrlError::Empty);
    }
    if link.chars().count() > MAX_URL_CHARS {
        return Err(OpenUrlError::TooLong);
    }
    // `https://` is ASCII; `get` keeps a multibyte character at that offset from panicking.
    let prefix = "https://";
    match link.get(..prefix.len()) {
        Some(head) if head.eq_ignore_ascii_case(prefix) => (),
        _ => return Err(OpenUrlError::Scheme),
    }
    let rest = &link[prefix.len()..];
    // Whitespace and control characters never belong in a URL the model wrote, and a newline
    // would reach the opener as an argument boundary without one.
    if rest.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(OpenUrlError::Invalid);
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    // Credentials in the authority (`https://user:secret@host`) are refused: no link the model
    // writes needs to carry a password, and the browser would send it.
    if authority.is_empty() || authority.contains('@') {
        return Err(OpenUrlError::Invalid);
    }
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    if host.is_empty() || !host.chars().any(|c| c.is_ascii_alphanumeric()) {
        return Err(OpenUrlError::Invalid);
    }
    if let Some(port) = port {
        if port.is_empty()
            || !port.chars().all(|c| c.is_ascii_digit())
            || port.parse::<u16>().is_err()
        {
            return Err(OpenUrlError::Invalid);
        }
    }
    Ok(link)
}

/// How a validated link is launched on one OS. Pure so Windows/Linux/macOS are testable from any
/// host: Windows prefers the native shell (`ShellExecuteW`), with the resolved `explorer.exe` as
/// fallback; Linux/macOS spawn the resolved opener program. Never a `cmd /C start` line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub opener: &'static str,
    pub url: String,
    pub native_shell: bool,
}

/// Plans the launch for `platform` without running anything.
pub fn plan(platform: Platform, url: &str) -> Launch {
    match platform {
        Platform::Windows => Launch {
            opener: "explorer.exe",
            url: url.to_owned(),
            native_shell: true,
        },
        Platform::Linux | Platform::MacOs => Launch {
            opener: platform.opener(),
            url: url.to_owned(),
            native_shell: false,
        },
    }
}

/// One variable ADA changed (or removed) in its own Linux process, with the value the user had
/// before ADA touched it. The browser child gets the original user environment, not ADA's
/// synthetic GTK/WebKit/locale values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvOverride {
    pub name: &'static str,
    pub original: Option<OsString>,
}

static INJECTED_ENV: Mutex<Vec<EnvOverride>> = Mutex::new(Vec::new());

/// Records a variable ADA injected at start-up before changing the process environment.
pub fn record_injected_env(name: &'static str, original: Option<OsString>) {
    let mut entries = INJECTED_ENV.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(existing) = entries.iter_mut().find(|entry| entry.name == name) {
        existing.original = original;
    } else {
        entries.push(EnvOverride { name, original });
    }
}

/// Computes the child environment without inheriting ADA's injected Linux values. User-defined
/// variables survive as they were before ADA changed them; on macOS/Windows ADA injects nothing,
/// so the environment passes through unchanged.
pub fn plan_environment(
    platform: Platform,
    vars: impl IntoIterator<Item = (OsString, OsString)>,
    overrides: &[EnvOverride],
) -> Vec<(OsString, OsString)> {
    let mut environment: BTreeMap<OsString, OsString> = vars.into_iter().collect();
    if platform == Platform::Linux {
        for entry in overrides {
            let key = OsString::from(entry.name);
            match &entry.original {
                Some(value) => {
                    environment.insert(key, value.clone());
                }
                None => {
                    environment.remove(&key);
                }
            }
        }
    }
    environment.into_iter().collect()
}

fn child_environment(platform: Platform) -> Vec<(OsString, OsString)> {
    let overrides = INJECTED_ENV
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    plan_environment(platform, std::env::vars_os(), &overrides)
}

/// Runs the opener without a shell, passing only the URL and the user's environment, and without
/// waiting for it. No flags or size/resolution values are ever added.
pub fn spawn(platform: Platform, url: &str) -> io::Result<()> {
    let launch = plan(platform, url);
    #[cfg(target_os = "windows")]
    if launch.native_shell
        && crate::platform::winapi::shell_execute_open(&launch.url).is_ok()
    {
        return Ok(());
    }
    let opener = crate::platform::desktop::resolve_opener(launch.opener);
    let environment = child_environment(platform);
    Command::new(opener)
        .arg(&launch.url)
        .env_clear()
        .envs(environment)
        .spawn()
        .map(drop)
}

/// `{ action, ok, url, error? }`. `url` is what the request named, when it named one.
pub fn reply(data: &Value, result: Result<String, OpenUrlError>) -> Value {
    let url = data.get("url").and_then(Value::as_str);
    match result {
        Ok(_) => json!({ "action": OPEN_URL, "ok": true, "url": url }),
        Err(error) => json!({
            "action": OPEN_URL,
            "ok": false,
            "url": url,
            "error": error.to_string(),
        }),
    }
}

/// Validates `data`, launches through `launcher` and builds the reply. `launcher` is [`spawn`] in
/// the shell; tests give it one that records instead of running anything.
pub fn run(
    platform: Platform,
    data: &Value,
    launcher: impl FnOnce(Platform, &str) -> io::Result<()>,
) -> Value {
    let result = serde_json::from_value::<Request>(data.clone())
        .map_err(|error| OpenUrlError::Malformed(error.to_string()))
        .and_then(|request| validate(&request.url).map(str::to_owned))
        .and_then(|link| {
            launcher(platform, &link).map_err(|source| OpenUrlError::Launch { source })?;
            Ok(link)
        });
    reply(data, result)
}

/// The shell's entry point: the real platform, the real opener.
pub fn handle(data: &Value) -> Value {
    run(Platform::current(), data, spawn)
}

