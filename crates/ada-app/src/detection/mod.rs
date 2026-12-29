//! Platform, engine, toolchain, stack, agent, REA and doctor detection for ADA.
//!
//! The engine inventory, compiler checks, catalogs and agent list are ported/adapted from
//! `storytold/craft-anything` (MIT OR Apache-2.0). Detection runs on a worker thread and is
//! published through [`EVENT`] and as the top-level `snapshot.detection` object.

pub mod agents;
pub mod doctor;
pub mod engines;
pub mod rea;
pub mod stacks;
pub mod toolchains;

use std::path::Path;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::platform::dirs::TargetOs;
use doctor::DoctorCheck;
use rea::{ReaState, ReaStatus};

/// Host event name carrying the detection object once the background probe ends.
pub const EVENT: &str = "detection";

/// Host command asking the shell to probe detection again on a worker thread.
pub const REFRESH: &str = "ada.detection.refresh";
pub const COMMANDS: [&str; 1] = [REFRESH];

#[derive(Debug, Default)]
struct RefreshState {
    running: bool,
    pending: bool,
}

/// Coalesces detection refresh requests into one worker at a time without losing a later
/// install/verify request: a request while a probe runs marks one follow-up pass, and the worker
/// loops only when that follow-up is pending. No probe runs concurrently with another.
#[derive(Debug, Clone, Default)]
pub struct RefreshGate {
    state: Arc<Mutex<RefreshState>>,
}

impl RefreshGate {
    /// Returns `true` when the caller must spawn a worker now; `false` when one is already running
    /// and the request was coalesced into a single follow-up pass.
    pub fn request(&self) -> bool {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if state.running {
            state.pending = true;
            false
        } else {
            state.running = true;
            state.pending = false;
            true
        }
    }

    /// Called after one probe pass finished: `true` keeps the gate owned by the same worker for
    /// the pending follow-up pass; `false` releases it.
    pub fn finish_pass(&self) -> bool {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if state.pending {
            state.pending = false;
            true
        } else {
            state.running = false;
            false
        }
    }

    /// Releases the gate when its worker could not be spawned.
    pub fn abort(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        state.running = false;
        state.pending = false;
    }

    /// Whether a worker currently owns the gate (for tests and diagnostics).
    pub fn is_running(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .running
    }
}

/// One engine row of `snapshot.detection.engines`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineRow {
    pub id: String,
    pub name: String,
    pub ready: bool,
    pub version: Option<String>,
    pub program: Option<String>,
    pub needs: String,
}

impl EngineRow {
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "ready": self.ready,
            "version": self.version,
            "program": self.program,
            "needs": self.needs,
        })
    }
}

/// Everything `snapshot.detection` carries. Unknown values stay `null` or `[]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detection {
    pub engines: Vec<EngineRow>,
    pub toolchains: Vec<toolchains::ToolchainEntry>,
    pub stacks: Vec<stacks::StackOption>,
    pub agents: Vec<agents::AgentRow>,
    pub rea: ReaStatus,
    pub doctor: Vec<DoctorCheck>,
}

impl Detection {
    pub fn to_json(&self) -> Value {
        json!({
            "engines": self.engines.iter().map(EngineRow::to_json).collect::<Vec<_>>(),
            "toolchains": self.toolchains.iter().map(toolchains::ToolchainEntry::to_json).collect::<Vec<_>>(),
            "stacks": self.stacks.iter().map(stacks::StackOption::to_json).collect::<Vec<_>>(),
            "agents": self.agents.iter().map(agents::AgentRow::to_json).collect::<Vec<_>>(),
            "rea": self.rea.to_json(),
            "doctor": self.doctor.iter().map(DoctorCheck::to_json).collect::<Vec<_>>(),
        })
    }
}

/// The placeholder carried by the first snapshot before the worker thread finishes: catalogs are
/// static and known, while machine-dependent lists stay honestly empty.
pub fn pending() -> Value {
    json!({
        "engines": [],
        "toolchains": [],
        "stacks": stacks::options().iter().map(stacks::StackOption::to_json).collect::<Vec<_>>(),
        "agents": [],
        "rea": {
            "state": ReaState::Unavailable.as_str(),
            "directory": Value::Null,
            "version": Value::Null,
            "node": Value::Null,
            "error": Value::Null,
        },
        "doctor": [],
    })
}

/// The `snapshot.detection` value: the last probe or the honest pending shape.
pub fn snapshot(detection: Option<&Detection>) -> Value {
    detection.map_or_else(pending, Detection::to_json)
}

fn os_name(os: TargetOs) -> &'static str {
    match os {
        TargetOs::Linux => "linux",
        TargetOs::MacOs => "macos",
        TargetOs::Windows => "windows",
        TargetOs::Other => std::env::consts::OS,
    }
}

/// Probes this computer. Call from a worker thread: it reads files/directories and may run bounded
/// local `--version` probes (2 s timeout); it touches no network, keyring or secret.
pub fn probe(store: &Path) -> Detection {
    let places = engines::Places::here(store.to_path_buf());
    probe_with_places(&places, TargetOs::current())
}

/// [`probe`] over explicit [`engines::Places`] and OS, for tests and OS simulation.
pub fn probe_with_places(places: &engines::Places, os: TargetOs) -> Detection {
    let inventory = engines::inventory_for(places, os);
    let toolchains = toolchains::probe_for(places, inventory.best(engines::Builder::Unreal), os);
    let engines = engines::Builder::ALL
        .into_iter()
        .map(|builder| {
            let best = inventory.best(builder);
            EngineRow {
                id: builder.id().to_owned(),
                name: builder.name().to_owned(),
                ready: inventory.ready(builder),
                version: best.and_then(|installed| installed.version.clone()),
                program: best.map(|installed| installed.program.display().to_string()),
                needs: builder.needs_for(os_name(os)).to_owned(),
            }
        })
        .collect();
    let mut detection = Detection {
        engines,
        toolchains,
        stacks: stacks::options(),
        agents: agents::detect(),
        rea: rea::probe(),
        doctor: Vec::new(),
    };
    detection.doctor = doctor::checks(&detection, os);
    detection
}

