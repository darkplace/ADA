//! Read-only health checks for `snapshot.detection.doctor`.
//!
//! Adapted from the read-only check model of `storytold/craft-anything`
//! `crates/setup/src/doctor.rs` (MIT OR Apache-2.0, Copyright Craft Anything contributors).
//! ADA's checks cover platform, engines, toolchains, CLI agents and REA only; they never touch
//! the network, the keyring, credentials or the store, and never execute a remediation.

use super::agents::AgentRow;
use super::engines::Builder;
use super::rea::{ReaState, ReaStatus};
use super::toolchains::ToolchainEntry;
use super::{Detection, EngineRow};
use crate::platform::dirs::TargetOs;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckStatus {
    Ok,
    Info,
    Warn,
    Fail,
}

impl CheckStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Fail => "fail",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoctorCheck {
    pub name: String,
    pub status: CheckStatus,
    pub message: String,
    pub remediation: Option<String>,
}

impl DoctorCheck {
    fn new(name: impl Into<String>, status: CheckStatus, message: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            status,
            message: message.into(),
            remediation: None,
        }
    }

    fn fix(mut self, remediation: impl Into<String>) -> Self {
        self.remediation = Some(remediation.into());
        self
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "name": self.name,
            "status": self.status.as_str(),
            "message": self.message,
            "remediation": self.remediation,
        })
    }
}

fn engine_page(id: &str) -> &'static str {
    match id {
        "unity" => Builder::Unity.download_page(),
        "unreal" => Builder::Unreal.download_page(),
        "godot" => Builder::Godot.download_page(),
        _ => Builder::Rust.download_page(),
    }
}

fn missing_cpp_remediation(os: TargetOs) -> &'static str {
    match os {
        TargetOs::MacOs => "Install Xcode from the App Store and open it once.",
        TargetOs::Windows => {
            "Install Visual Studio with the 'Game development with C++' workload (MSVC and clang)."
        }
        TargetOs::Linux | TargetOs::Other => {
            "Install Unreal Engine with its bundled Linux Clang C++ toolchain (Engine/Extras/ThirdPartyNotUE/SDKs/HostLinux/Linux_x64)."
        }
    }
}

fn engine_check(row: &EngineRow, os: TargetOs) -> DoctorCheck {
    let name = format!("engine:{}", row.id);
    if row.ready {
        let version = row
            .version
            .as_deref()
            .map(|version| format!(" {version}"))
            .unwrap_or_default();
        let program = row
            .program
            .as_deref()
            .map(|program| format!(" at {program}"))
            .unwrap_or_default();
        return DoctorCheck::new(
            name,
            CheckStatus::Ok,
            format!("{}{version} is ready{program}.", row.name),
        );
    }
    if row.program.is_some() {
        let version = row
            .version
            .as_deref()
            .map(|version| format!(" {version}"))
            .unwrap_or_default();
        let remediation = if row.id == Builder::Unreal.id() {
            missing_cpp_remediation(os)
        } else {
            row.needs.as_str()
        };
        return DoctorCheck::new(
            name,
            CheckStatus::Fail,
            format!(
                "{}{version} is installed but its required toolchain is missing.",
                row.name
            ),
        )
        .fix(remediation);
    }
    DoctorCheck::new(
        name,
        CheckStatus::Info,
        format!("{} not found (optional).", row.name),
    )
    .fix(format!(
        "Install {} from {}",
        row.name,
        engine_page(&row.id)
    ))
}

fn toolchain_check(row: &ToolchainEntry, unreal_installed: bool, os: TargetOs) -> DoctorCheck {
    let name = format!("toolchain:{}", row.id);
    if row.found {
        let path = row
            .path
            .as_ref()
            .map(|path| format!(" at {}", path.display()))
            .unwrap_or_default();
        let version = row
            .version
            .as_deref()
            .map(|version| format!(" {version}"))
            .unwrap_or_default();
        return DoctorCheck::new(
            name,
            CheckStatus::Ok,
            format!("{}{version} found{path} ({}).", row.name, row.needed_for),
        );
    }
    let required = row.needed_for.to_ascii_lowercase().contains("unreal") && unreal_installed;
    let remediation = if required {
        missing_cpp_remediation(os)
    } else {
        match row.id.as_str() {
            "cargo" => "Install the Rust toolchain from https://rustup.rs",
            "xcode" => "Install Xcode from the App Store and open it once.",
            "msvc" => "Install Visual Studio with the 'Game development with C++' workload.",
            "clang" => "Install LLVM/Clang or the Unreal Engine bundled C++ toolchain.",
            _ => "Install the toolchain needed by this build.",
        }
    };
    DoctorCheck::new(
        name,
        if required {
            CheckStatus::Fail
        } else {
            CheckStatus::Info
        },
        format!("{} not found ({}).", row.name, row.needed_for),
    )
    .fix(remediation)
}

fn agent_check(row: &AgentRow) -> DoctorCheck {
    let name = format!("agent:{}", row.id);
    if row.detected {
        DoctorCheck::new(
            name,
            CheckStatus::Ok,
            format!("{} is installed ({}).", row.name, row.reason),
        )
    } else {
        DoctorCheck::new(
            name,
            CheckStatus::Info,
            format!("{} is not installed.", row.name),
        )
        .fix(format!(
            "Install {} and make sure its command is on PATH or in a usual install folder.",
            row.name
        ))
    }
}

fn rea_check(rea: &ReaStatus) -> DoctorCheck {
    let expected = super::rea::REA_VERSION;
    if rea.state == ReaState::Ok {
        if rea.version.as_deref() != Some(expected) {
            let message = match rea.version.as_deref() {
                Some(observed) => format!(
                    "REA version {observed} does not match {expected} (rea-version-mismatch)."
                ),
                None => format!(
                    "REA {expected} installation required (version not declared) (rea-version)."
                ),
            };
            return DoctorCheck::new("rea", CheckStatus::Fail, message).fix(format!(
                "Install rea-agents@{expected} and make sure the REA installation declares version {expected}."
            ));
        }
        let version = rea
            .version
            .as_deref()
            .map(|version| format!(" {version}"))
            .unwrap_or_default();
        let directory = rea
            .directory
            .as_ref()
            .map(|path| format!(" at {}", path.display()))
            .unwrap_or_default();
        let node = rea
            .node
            .as_ref()
            .map(|path| format!(" with Node {}", path.display()))
            .unwrap_or_default();
        return DoctorCheck::new(
            "rea",
            CheckStatus::Ok,
            format!("REA{version} found{directory}{node}."),
        );
    }
    let detail = rea
        .error
        .as_deref()
        .unwrap_or("REA is unavailable on this computer.");
    let node_problem = rea.node.is_some()
        && (detail.contains("does not satisfy") || detail.contains("cannot run Node.js"));
    let version_problem = detail.contains("does not match 7.2.0")
        || detail.contains("REA 7.2.0 installation required");
    let message = if version_problem {
        let suffix = if rea.version.is_some() {
            " (rea-version-mismatch)"
        } else {
            " (rea-version)"
        };
        format!("{detail}{suffix}")
    } else {
        detail.to_owned()
    };
    let remediation = if node_problem {
        format!(
            "Install a Node.js release inside the REA 7.2.0 engine range {} and make sure `node` resolves to it.",
            super::rea::REA_NODE_RANGE
        )
    } else if version_problem {
        format!(
            "Install rea-agents@7.2.0 (exact version 7.2.0) and a Node.js release inside {}.",
            super::rea::REA_NODE_RANGE
        )
    } else {
        format!(
            "Install REA (rea-agents) and a Node.js release inside {} (REA 7.2.0 engine range), then make sure both are on PATH or in the usual install folders for this operating system.",
            super::rea::REA_NODE_RANGE
        )
    };
    DoctorCheck::new(
        "rea",
        if node_problem || version_problem {
            CheckStatus::Fail
        } else {
            CheckStatus::Warn
        },
        message,
    )
    .fix(remediation)
}

/// Builds the read-only doctor checks from an already computed detection result.
pub fn checks(detection: &Detection, os: TargetOs) -> Vec<DoctorCheck> {
    let mut checks = Vec::new();
    checks.push(DoctorCheck::new(
        "platform",
        CheckStatus::Ok,
        format!("{} ({})", os_name(os), std::env::consts::ARCH),
    ));
    for engine in &detection.engines {
        checks.push(engine_check(engine, os));
    }
    let unreal_installed = detection
        .engines
        .iter()
        .any(|engine| engine.id == Builder::Unreal.id() && engine.program.is_some());
    for toolchain in &detection.toolchains {
        checks.push(toolchain_check(toolchain, unreal_installed, os));
    }
    for agent in &detection.agents {
        checks.push(agent_check(agent));
    }
    checks.push(rea_check(&detection.rea));
    checks
}

fn os_name(os: TargetOs) -> &'static str {
    match os {
        TargetOs::Linux => "linux",
        TargetOs::MacOs => "macos",
        TargetOs::Windows => "windows",
        TargetOs::Other => std::env::consts::OS,
    }
}

