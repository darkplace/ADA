//! Environment overrides that exist only in debug builds (`security-hardening-1`, M-07).
//!
//! `ADA_NSH_BUNDLE` swaps the whole UI bundle, `ADA_KEYRING=memory` swaps the key store and
//! `ADA_BUILDER_REQUEST` starts a build without a click and `ADA_TERMINAL_CMD` writes to a PTY. A release binary must not let the
//! environment change any of them: the variable is ignored and one line is logged.
//! The navigation hooks (`ADA_PANEL`, `ADA_SCREEN`, …) are not here: they execute nothing.

use std::ffi::OsString;

/// Whether the environment may override anything in this build.
pub(crate) fn allow_env_override(debug: bool) -> bool {
    debug
}

/// The value of a debug-only variable: `value` when overrides are allowed, otherwise `None` and
/// one log line when the variable was set.
pub(crate) fn debug_only(name: &str, value: Option<OsString>, debug: bool) -> Option<OsString> {
    let value = value?;
    if allow_env_override(debug) {
        Some(value)
    } else {
        eprintln!("ADA: {name} is ignored in release builds");
        None
    }
}

/// [`debug_only`] for the process environment and the current build profile.
pub(crate) fn debug_only_env(name: &str) -> Option<OsString> {
    debug_only(name, std::env::var_os(name), cfg!(debug_assertions))
}

