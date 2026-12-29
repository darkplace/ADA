//! The Builder's own harness: it starts a detected CLI coding agent inside
//! `<project folder>/.ada/builder`, streams its real activity into a persisted run, and lets the
//! views open the output it produced. Nothing here is an external sidecar: the agent comes from
//! [`crate::detection::agents`] and runs through the specialist CLI runners.
//!
//! Modules:
//!
//! * [`backend`]: which detected agent drives a build (`builder.backend.status|configure`).
//! * [`runs`]: `builder.start|cancel|runs` and the `builder.run`/`builder.runs` events.
//! * [`play`]: `builder.play`, opens the workspace output with the OS opener or says `no output`.
//! * [`media`]: `builder.media.import`, copies build files into the project's media library.
use std::path::{Path, PathBuf};

pub mod backend;
pub mod media;
pub mod play;
pub mod runs;

/// The project-relative folder the Builder works in.
pub const WORKSPACE: &str = ".ada/builder";

/// `<project folder>/.ada/builder`: the only folder a Builder agent is asked to write to.
pub fn workspace(folder: &Path) -> PathBuf {
    folder.join(".ada").join("builder")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Ready,
    Missing,
    Failed,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Missing => "missing",
            Self::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code {
    Missing,
    ConfigureFailed,
}

impl Code {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::ConfigureFailed => "configure-failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub code: Code,
    pub message: String,
}

impl Failure {
    pub(crate) fn new(code: Code, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

