//! Cross-platform desktop integration: opening paths/URLs, window chrome/hide helpers,
//! desktop notifications, and file picker backends.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::platform::host::Window;

fn windows_candidates(root: Option<&str>, relative: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(root) = root.filter(|root| !root.trim().is_empty()) {
        let root = root.trim().trim_matches('"').trim_end_matches(['\\', '/']);
        paths.push(PathBuf::from(format!("{root}\\{relative}")));
    }
    let fallback = PathBuf::from(format!(r"C:\Windows\{relative}"));
    if !paths.contains(&fallback) {
        paths.push(fallback);
    }
    paths
}

/// The absolute locations that are preferred (or fall back) for a system opener name. Pure so the
/// per-OS preference can be tested from any host without spawning anything. Covers Windows
/// `explorer(.exe)`, `powershell(.exe)`, `pwsh(.exe)` and `cmd(.exe)` plus the Linux/macOS openers.
fn preferred_openers(name: &str, system_root: Option<&str>) -> Vec<PathBuf> {
    match name {
        "xdg-open" => vec![
            PathBuf::from("/usr/bin/xdg-open"),
            PathBuf::from("/usr/local/bin/xdg-open"),
        ],
        "open" => vec![PathBuf::from("/usr/bin/open")],
        "osascript" => vec![PathBuf::from("/usr/bin/osascript")],
        "explorer.exe" | "explorer" => windows_candidates(system_root, "explorer.exe"),
        "powershell" | "powershell.exe" => windows_candidates(
            system_root,
            r"System32\WindowsPowerShell\v1.0\powershell.exe",
        ),
        "pwsh" | "pwsh.exe" => vec![PathBuf::from(r"C:\Program Files\PowerShell\7\pwsh.exe")],
        "cmd" | "cmd.exe" => windows_candidates(system_root, r"System32\cmd.exe"),
        _ => Vec::new(),
    }
}

/// Whether the system location is preferred over `PATH` for this opener name (macOS `open` /
/// `osascript`, Windows `explorer.exe`). Linux `xdg-open` and Windows `powershell`/`pwsh`/`cmd`
/// try `PATH` first and fall back to their usual locations.
fn prefers_system_opener(name: &str) -> bool {
    matches!(name, "open" | "osascript" | "explorer.exe" | "explorer")
}

fn resolve_existing_with(
    name: &str,
    from_path: Option<PathBuf>,
    exists: impl Fn(&Path) -> bool,
    system_root: Option<&str>,
) -> Option<PathBuf> {
    let preferred = preferred_openers(name, system_root)
        .into_iter()
        .find(|path| exists(path));
    if prefers_system_opener(name) && preferred.is_some() {
        return preferred;
    }
    from_path.or(preferred)
}

/// Pure opener resolution: `from_path` is what `PATH` lookup returned (if anything), `exists`
/// checks a preferred location. No shell, never assumes a fixed installation exists.
pub(crate) fn resolve_opener_with(
    name: &str,
    from_path: Option<PathBuf>,
    exists: impl Fn(&Path) -> bool,
    system_root: Option<&str>,
) -> PathBuf {
    resolve_existing_with(name, from_path, exists, system_root)
        .unwrap_or_else(|| PathBuf::from(name))
}

/// The first existing opener: `PATH` lookup plus the per-OS usual locations with the same
/// preference rules as [`resolve_opener`]. Returns `None` when nothing exists so callers that need
/// an optional tool can tell.
#[allow(dead_code)]
pub(crate) fn resolve_existing_opener(name: &str) -> Option<PathBuf> {
    let system_root = std::env::var("SystemRoot").ok();
    resolve_existing_with(
        name,
        crate::platform::process::which(name),
        |path| path.is_file(),
        system_root.as_deref(),
    )
}

/// Resolves a system opener name from `PATH`, falling back to the usual per-OS locations (macOS
/// `/usr/bin/open` and Windows `%SystemRoot%\explorer.exe` / `C:\Windows\explorer.exe` are
/// preferred before `PATH`; `explorer`, `powershell`, `pwsh` and `cmd` have their usual Windows
/// fallbacks). Never assumes a fixed installation path: when nothing is found the bare name is
/// returned and the spawn reports the OS error.
pub(crate) fn resolve_opener(name: &str) -> PathBuf {
    let system_root = std::env::var("SystemRoot").ok();
    resolve_opener_with(
        name,
        crate::platform::process::which(name),
        |path| path.is_file(),
        system_root.as_deref(),
    )
}

/// The PowerShell binary for native Windows dialogs: Windows PowerShell when it exists, else
/// PowerShell 7 (`pwsh`), else the resolved PowerShell name so the spawn reports the OS error.
#[cfg(target_os = "windows")]
pub(crate) fn resolve_powershell() -> PathBuf {
    let powershell = resolve_opener("powershell");
    if powershell.is_file() {
        return powershell;
    }
    let pwsh = resolve_opener("pwsh");
    if pwsh.is_file() { pwsh } else { powershell }
}

/// Opens a local filesystem path with the system file manager / default opener.
pub fn open_path(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    let opener = "xdg-open";
    #[cfg(target_os = "macos")]
    let opener = "open";
    #[cfg(target_os = "windows")]
    let opener = "explorer.exe";
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = path;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "open_path is not supported on this platform",
        ))
    }
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    {
        Command::new(resolve_opener(opener))
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(drop)
    }
}

/// Escapes a string for an AppleScript double-quoted literal: backslash, quote, line breaks and
/// other control characters cannot break out of the script or put extra lines in the text.
#[allow(dead_code)]
pub(crate) fn apple_script_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// Escapes a string for a PowerShell single-quoted literal by doubling the quote.
#[allow(dead_code)]
pub(crate) fn powershell_escape(text: &str) -> String {
    text.replace('\'', "''")
}

/// The `Filter` value of a Windows save dialog from bare extension filters (without the dot):
/// `JSON (*.json)|*.json|All files (*.*)|*.*`.
#[allow(dead_code)]
pub(crate) fn powershell_save_filter(filters: &[String]) -> String {
    let mut parts: Vec<String> = filters
        .iter()
        .map(|ext| {
            let label = ext.to_ascii_uppercase();
            format!("{label} (*.{ext})|*.{ext}")
        })
        .collect();
    parts.push("All files (*.*)|*.*".into());
    parts.join("|")
}

/// Pure AppleScript for the macOS save dialog (`choose file name` + `default name`). Compiled on
/// every host so it can be tested without opening a dialog.
#[allow(dead_code)]
pub(crate) fn macos_save_script(title: &str, suggested_name: Option<&str>) -> String {
    let mut expr = format!(
        "choose file name with prompt \"{}\"",
        apple_script_escape(title)
    );
    if let Some(name) = suggested_name.filter(|name| !name.is_empty()) {
        expr.push_str(&format!(
            " default name \"{}\"",
            apple_script_escape(name)
        ));
    }
    format!("return POSIX path of ({expr})")
}

/// Pure PowerShell for the Windows save dialog (`SaveFileDialog` with `FileName`, `Filter`,
/// `DefaultExt`, `OverwritePrompt`). Compiled on every host so it can be tested without opening a
/// dialog.
#[allow(dead_code)]
pub(crate) fn windows_save_script(
    title: &str,
    suggested_name: Option<&str>,
    filters: &[String],
) -> String {
    let title = powershell_escape(title);
    let name = powershell_escape(suggested_name.unwrap_or(""));
    let filter = powershell_escape(&powershell_save_filter(filters));
    let default_ext = filters.first().map(|ext| powershell_escape(ext)).unwrap_or_default();
    format!(
        "Add-Type -AssemblyName System.Windows.Forms; \
         $d = New-Object System.Windows.Forms.SaveFileDialog; \
         $d.Title = '{title}'; \
         $d.FileName = '{name}'; \
         $d.Filter = '{filter}'; \
         $d.DefaultExt = '{default_ext}'; \
         $d.AddExtension = $true; \
         $d.OverwritePrompt = $true; \
         if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {{ Write-Output $d.FileName }}"
    )
}

/// Hides the window from the desktop / taskbar (GTK 4 on Linux; on macOS/Windows the action is
/// delegated to the views as `ada.window.action`, a documented no-op without mounted views).
pub fn hide_window(window: &Window) -> Result<(), String> {
    apply_window_action(window, crate::window::Action::Hide)
}

/// Shows a previously hidden window (GTK 4 on Linux; on macOS/Windows the action is delegated to
/// the views as `ada.window.action`, a documented no-op without mounted views).
pub fn show_window(window: &Window) -> Result<(), String> {
    apply_window_action(window, crate::window::Action::Show)
}

/// Applies one window lifecycle action on the platform the shell runs on.
pub fn apply_window_action(
    window: &Window,
    action: crate::window::Action,
) -> Result<(), String> {
    window.apply(action)
}

/// Requests frameless window hints. On Linux GTK 4 turns off server decorations; on Windows the
/// host declares client-side chrome (`Ok(())`) while the views request the NSH `frame: "none"`
/// window; on macOS the system frame is kept.
pub fn undecorate_window(window: &Window) -> Result<(), String> {
    window.undecorate()
}

/// Queries whether the window has a native server frame (`false` when undecorated or when the
/// host declares client-drawn chrome, as Windows does).
pub fn window_has_frame(window: &Window) -> Option<bool> {
    window.has_frame()
}

/// Queries the native frame extents `(left, right, top, bottom)` if available (`None` when there
/// is no server frame, as on Windows' client-drawn window).
pub fn window_frame_extents(window: &Window) -> Option<[u32; 4]> {
    window.frame_extents()
}

/// Cuts `text` to at most `max_units` UTF-16 code units without splitting a surrogate pair.
/// Pure so the Windows struct-field limits can be checked from any host.
#[allow(dead_code)]
pub(crate) fn truncate_utf16(text: &str, max_units: usize) -> Vec<u16> {
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.len() <= max_units {
        return units;
    }
    let mut cut = max_units;
    if cut > 0 && (0xD800..=0xDBFF).contains(&units[cut - 1]) {
        cut -= 1;
    }
    units[..cut].to_vec()
}

/// Sends a desktop notification.
pub fn send_notification(summary: &str, body: &str, app_name: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        notify_rust::Notification::new()
            .summary(summary)
            .body(body)
            .appname(app_name)
            .show()
            .map(drop)
            .map_err(|error| error.to_string())
    }
    #[cfg(target_os = "macos")]
    {
        let _ = (summary, body, app_name);
        Err("desktop notifications on macOS are delivered through the host views (ada.notify)".into())
    }
    #[cfg(target_os = "windows")]
    {
        // A WinRT toast needs a registered AppUserModelID (`SetCurrentExplicitApplicationID` or a
        // shortcut's LSTC), which belongs to install/packaging (out of scope here, A3OS-26);
        // without one the guaranteed native path is the Shell_NotifyIconW balloon, and no
        // success is fabricated if the shell rejects it.
        crate::platform::winapi::shell_notify_info(app_name, summary, body)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = (summary, body, app_name);
        Err("desktop notifications are not supported on this platform".into())
    }
}

/// File picker outcome for non-Linux backends (`osascript` on macOS, PowerShell on Windows).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativePickOutcome {
    Selected(Vec<PathBuf>),
    Cancelled,
    Unavailable(String),
}

/// Runs a native file/folder dialog on macOS (`osascript`) or Windows (PowerShell).
#[cfg(not(target_os = "linux"))]
pub fn native_file_pick(
    title: &str,
    directory: bool,
    multiple: bool,
    initial_dir: Option<&Path>,
) -> NativePickOutcome {
    #[cfg(target_os = "macos")]
    {
        let mut expr = if directory {
            format!("choose folder with prompt \"{}\"", apple_script_escape(title))
        } else {
            format!("choose file with prompt \"{}\"", apple_script_escape(title))
        };
        if multiple && !directory {
            expr.push_str(" with multiple selections allowed");
        }
        if let Some(dir) = initial_dir {
            expr.push_str(&format!(
                " default location POSIX file \"{}\"",
                apple_script_escape(&dir.to_string_lossy())
            ));
        }
        let script = if multiple && !directory {
            format!(
                "set itemsList to ({expr})\nset out to \"\"\nrepeat with f in itemsList\nset out to out & POSIX path of f & linefeed\nend repeat\nreturn out"
            )
        } else {
            format!("return POSIX path of ({expr})")
        };
        let output = match Command::new(resolve_opener("osascript"))
            .args(["-e", &script])
            .output()
        {
            Ok(out) => out,
            Err(err) => return NativePickOutcome::Unavailable(err.to_string()),
        };
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            if stderr.contains("-128") {
                return NativePickOutcome::Cancelled;
            }
            return NativePickOutcome::Unavailable(stderr.trim().to_string());
        }
        let paths: Vec<PathBuf> = String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(PathBuf::from)
            .collect();
        if paths.is_empty() {
            NativePickOutcome::Cancelled
        } else {
            NativePickOutcome::Selected(paths)
        }
    }
    #[cfg(target_os = "windows")]
    {
        let esc = powershell_escape;
        let init = initial_dir
            .map(|d| esc(&d.to_string_lossy()))
            .unwrap_or_default();
        let ps = if directory {
            format!(
                "Add-Type -AssemblyName System.Windows.Forms; \
                 $d = New-Object System.Windows.Forms.FolderBrowserDialog; \
                 $d.Description = '{}'; \
                 if ('{}' -ne '') {{ $d.SelectedPath = '{}' }}; \
                 if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {{ Write-Output $d.SelectedPath }}",
                esc(title),
                init,
                init
            )
        } else {
            format!(
                "Add-Type -AssemblyName System.Windows.Forms; \
                 $d = New-Object System.Windows.Forms.OpenFileDialog; \
                 $d.Title = '{}'; \
                 $d.Multiselect = ${}; \
                 if ('{}' -ne '') {{ $d.InitialDirectory = '{}' }}; \
                 if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {{ $d.FileNames | ForEach-Object {{ Write-Output $_ }} }}",
                esc(title),
                if multiple { "true" } else { "false" },
                init,
                init
            )
        };
        let mut command = Command::new(resolve_powershell());
        command.args(["-NoProfile", "-STA", "-Command", &ps]);
        // Only the PowerShell console is hidden; the WinForms dialog stays visible.
        crate::platform::process::hide_console_window(&mut command);
        let output = match command.output() {
            Ok(out) => out,
            Err(err) => return NativePickOutcome::Unavailable(err.to_string()),
        };
        if !output.status.success() {
            return NativePickOutcome::Unavailable(
                String::from_utf8_lossy(&output.stderr).trim().to_string(),
            );
        }
        let paths: Vec<PathBuf> = String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(PathBuf::from)
            .collect();
        if paths.is_empty() {
            NativePickOutcome::Cancelled
        } else {
            NativePickOutcome::Selected(paths)
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (title, directory, multiple, initial_dir);
        NativePickOutcome::Unavailable("file picker unavailable on this platform".into())
    }
}

/// Runs a native save dialog on macOS (`osascript` `choose file name`) or Windows (PowerShell
/// `SaveFileDialog`). `title`, `suggested_name` and `filters` (bare extensions) reach the dialog.
#[cfg(not(target_os = "linux"))]
pub fn native_save_pick(
    title: &str,
    suggested_name: Option<&str>,
    filters: &[String],
) -> NativePickOutcome {
    #[cfg(target_os = "macos")]
    {
        let _ = filters;
        let script = macos_save_script(title, suggested_name);
        let output = match Command::new(resolve_opener("osascript"))
            .args(["-e", &script])
            .output()
        {
            Ok(out) => out,
            Err(err) => return NativePickOutcome::Unavailable(err.to_string()),
        };
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            if stderr.contains("-128") {
                return NativePickOutcome::Cancelled;
            }
            return NativePickOutcome::Unavailable(stderr.trim().to_string());
        }
        let path = String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(PathBuf::from);
        match path {
            Some(path) => NativePickOutcome::Selected(vec![path]),
            None => NativePickOutcome::Cancelled,
        }
    }
    #[cfg(target_os = "windows")]
    {
        let script = windows_save_script(title, suggested_name, filters);
        let mut command = Command::new(resolve_powershell());
        command.args(["-NoProfile", "-STA", "-Command", &script]);
        // Only the PowerShell console is hidden; the WinForms dialog stays visible.
        crate::platform::process::hide_console_window(&mut command);
        let output = match command.output() {
            Ok(out) => out,
            Err(err) => return NativePickOutcome::Unavailable(err.to_string()),
        };
        if !output.status.success() {
            return NativePickOutcome::Unavailable(
                String::from_utf8_lossy(&output.stderr).trim().to_string(),
            );
        }
        let path = String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(PathBuf::from);
        match path {
            Some(path) => NativePickOutcome::Selected(vec![path]),
            None => NativePickOutcome::Cancelled,
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (title, suggested_name, filters);
        NativePickOutcome::Unavailable("save dialog unavailable on this platform".into())
    }
}


