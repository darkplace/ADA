#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
// Windows: GUI subsystem so opening ADA from Explorer, a shortcut, ShellExecute or a scheduled
// task never creates a console window or `conhost`. Elevation itself is requested by the embedded
// PE manifest (`build.rs` + `ada.manifest`), so Windows shows one UAC prompt when creating the
// process and there is no self-relaunch. `--mcp` and `--debug-report` keep working with inherited
// or redirected stdio handles: Windows preserves the standard handles a parent passes through
// pipes/files (the MCP client and redirected output use those), while an unredirected GUI-subsystem
// launch simply has no console to attach to.

use std::ffi::OsStr;

/// WebKitGTK's DMA-BUF renderer fails to allocate its GBM buffers on X11 without a compositor
/// ("Failed to create GBM buffer of size 200x200") and the web view stays black. Disabling it
/// makes WebKit fall back to the software path, which renders.
const DMABUF_VAR: &str = "WEBKIT_DISABLE_DMABUF_RENDERER";

/// The value to give `DMABUF_VAR` when the user has not set it; `None` leaves it alone. A variable
/// the user defined, even empty or "0", is theirs and is never overridden.
fn dmabuf_default(current: Option<&OsStr>) -> Option<&'static str> {
    current.is_none().then_some("1")
}

/// WebKit multiplies wry's zoom by `Xft.dpi / 96`, so at 163 dpi a 16px page is drawn at ~40px.
/// GTK scales text by `GDK_DPI_SCALE`; `96 / dpi` cancels the multiplication out.
const DPI_SCALE_VAR: &str = "GDK_DPI_SCALE";

/// `96 / dpi` truncated to four decimals (163 -> "0.5889"), or `None` when no correction is
/// needed or possible: no dpi, a non-positive or non-finite one, or the 96 dpi baseline.
fn dpi_scale(dpi: Option<f64>) -> Option<String> {
    let dpi = dpi.filter(|dpi| dpi.is_finite() && *dpi > 0.0)?;
    if dpi == 96.0 {
        return None;
    }
    // The epsilon keeps exact quotients (96 / 120 = 0.8) from truncating one step low.
    let truncated = (96.0 * 10_000.0 / dpi + 1e-6).floor() / 10_000.0;
    Some(format!("{truncated:.4}"))
}

/// The `Xft.dpi` value in the output of `xrdb -query` ("Xft.dpi:\t163").
fn xft_dpi(xrdb_output: &str) -> Option<f64> {
    xrdb_output
        .lines()
        .find_map(|line| line.trim().strip_prefix("Xft.dpi:"))
        .and_then(|value| value.trim().parse().ok())
}

/// The value to give `GDK_DPI_SCALE`. A variable the user defined, even empty or "1", is theirs:
/// `read_dpi` is not even called then, so `xrdb` is only spawned when its answer would be used.
fn dpi_scale_default(
    current: Option<&OsStr>,
    read_dpi: impl FnOnce() -> Option<f64>,
) -> Option<String> {
    if current.is_some() {
        return None;
    }
    dpi_scale(read_dpi())
}

/// The Linux X resource query tool, resolved independently of the process PATH.
#[cfg(target_os = "linux")]
const XRDB_PATH: &str = "/usr/bin/xrdb";

/// `Xft.dpi` from the X resource database; `None` when `xrdb` is missing, fails or has no entry.
#[cfg(target_os = "linux")]
fn query_xft_dpi() -> Option<f64> {
    let output = std::process::Command::new(XRDB_PATH)
        .arg("-query")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    xft_dpi(&String::from_utf8_lossy(&output.stdout))
}

/// GTK 4 calls `setlocale(LC_ALL, "")` during `gtk_init()`, and QuickJS's `JSON.parse()` uses
/// locale-dependent C `strtod()`. Under comma-decimal Linux locales (`LC_NUMERIC=es_ES.UTF-8`),
/// that truncates dot-decimal floats (e.g. `0.22` -> `0`) across JSON parsing, including GLB
/// `baseColorFactor`. Forcing `LC_NUMERIC=C` before GTK/QuickJS initialize keeps `strtod()`
/// dot-decimal; when `LC_ALL` is set and non-empty we promote it to `LANG` (if `LANG` is unset or
/// empty) and remove `LC_ALL` so non-numeric locale categories keep working while `LC_NUMERIC=C`
/// takes effect.
#[cfg(target_os = "linux")]
fn numeric_locale_env_plan(
    lc_all: Option<&OsStr>,
    lang: Option<&OsStr>,
) -> (Option<std::ffi::OsString>, bool) {
    let Some(lc_all) = lc_all.filter(|value| !value.is_empty()) else {
        return (None, false);
    };
    let promote_lang = lang
        .filter(|value| !value.is_empty())
        .is_none()
        .then(|| lc_all.to_os_string());
    (promote_lang, true)
}

/// Runs before the GPUI platform, NSH or any thread exists, so nothing is reading the environment
/// while it is written and GTK/WebKit see the values when they initialize.
#[cfg(target_os = "linux")]
fn configure_webkit_environment() {
    // Prevent `setlocale(LC_ALL, "")` during `gtk_init()` from breaking QuickJS `JSON.parse()`
    // C `strtod()` under comma-decimal locales (`LC_NUMERIC=es_ES.UTF-8`, etc.).
    let lc_all = std::env::var_os("LC_ALL");
    let lang = std::env::var_os("LANG");
    let (promote_lang, remove_lc_all) =
        numeric_locale_env_plan(lc_all.as_deref(), lang.as_deref());
    if let Some(lang_value) = promote_lang {
        ada_app::open_url::record_injected_env("LANG", lang.clone());
        // SAFETY: single-threaded start of `main`, before `xrdb`, GPUI, GTK or NSH exist.
        unsafe { std::env::set_var("LANG", lang_value) };
    }
    if remove_lc_all {
        ada_app::open_url::record_injected_env("LC_ALL", lc_all.clone());
        // SAFETY: single-threaded start of `main`, before `xrdb`, GPUI, GTK or NSH exist.
        unsafe { std::env::remove_var("LC_ALL") };
    }
    ada_app::open_url::record_injected_env("LC_NUMERIC", std::env::var_os("LC_NUMERIC"));
    // SAFETY: single-threaded start of `main`, before `xrdb`, GPUI, GTK or NSH exist.
    unsafe { std::env::set_var("LC_NUMERIC", "C") };

    let current_dmabuf = std::env::var_os(DMABUF_VAR);
    if let Some(value) = dmabuf_default(current_dmabuf.as_deref()) {
        ada_app::open_url::record_injected_env(DMABUF_VAR, current_dmabuf);
        // SAFETY: still the single-threaded start of `main`; no other thread exists.
        unsafe { std::env::set_var(DMABUF_VAR, value) };
    }
    let current = std::env::var_os(DPI_SCALE_VAR);
    if let Some(value) = dpi_scale_default(current.as_deref(), query_xft_dpi) {
        ada_app::open_url::record_injected_env(DPI_SCALE_VAR, current);
        // SAFETY: still the single-threaded start of `main`; `xrdb` has already exited.
        unsafe { std::env::set_var(DPI_SCALE_VAR, value) };
    }
}

#[cfg(not(target_os = "linux"))]
fn configure_webkit_environment() {}

fn main() {
    // Commands without a UI are handled before querying X or configuring WebKit.
    match std::env::args_os().nth(1).as_deref().and_then(OsStr::to_str) {
        Some("--install-desktop") => {
            match ada_app::desktop_entry::integrate_current() {
                Ok(report) => {
                    let state = if report.desktop_changed || report.icon_changed {
                        "installed"
                    } else {
                        "up to date"
                    };
                    println!(
                        "ADA: desktop entry: {state}: {}",
                        report.desktop.display()
                    );
                    return;
                }
                Err(error) => {
                    eprintln!("ADA: desktop entry: {error}");
                    std::process::exit(1);
                }
            }
        }
        Some("--mcp") => {
            // UI-free MCP server: register the AppImage desktop entry when applicable, then serve.
            ada_app::desktop_entry::integrate_on_startup();
            std::process::exit(ada_app::mcp::run());
        }
        Some("--debug-report") => {
            if let Err(error) = ada_app::debug::print_report() {
                eprintln!("ADA: --debug-report: {error}");
                std::process::exit(1);
            }
            return;
        }
        _ => {}
    }
    // Linux AppImage launches register/update the user desktop entry and icon before the UI.
    // Non-AppImage installs do nothing; failures are logged and never block startup.
    ada_app::desktop_entry::integrate_on_startup();
    configure_webkit_environment();
    ada_app::run();
}

