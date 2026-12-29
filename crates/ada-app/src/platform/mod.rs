//! Cross-platform OS abstraction layer (`crate::platform`).
//!
//! All direct `rustix`, `std::os::unix`, `std::os::fd`, `notify_rust`, `ashpd`, `zbus`,
//! and `/proc/` access lives behind `#[cfg(...)]` gates in this module
//! so the rest of `ada-app` compiles cleanly on Linux, macOS, and Windows.

pub mod desktop;
pub mod dirs;
pub mod fs;
pub mod host;
pub mod ipc;
pub mod process;
pub mod procs;
pub mod pty;
pub mod sandbox;
pub mod sys;
#[cfg(target_os = "windows")]
pub(crate) mod winapi;
pub mod which;
