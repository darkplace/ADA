//! Bounded runtime limits for pipeline phases and Builder runs.
//!
//! Failure classification and retry/stagnation limits adapted from Craft Anything v0.7.0
//! (`crates/ai/src/failure.rs`, `crates/ai/src/rebuild/mod.rs`,
//! `crates/engine/src/workspace/progress.rs`, dual licensed MIT OR Apache-2.0). The implementation
//! is ADA's own: no code was copied.
//!
//! Rules:
//! - only transient failures (3) and rate-limited turns (up to 15) are retried, with bounded
//!   exponential waits and a total wait budget;
//! - configuration and authentication failures fail honestly and are never refined/retried;
//! - an empty turn is retried at most once;
//! - an operational check failure is retried at most once and is not treated as a build failure;
//! - at most 10 checks without a functional build and repeated unchanged workspace fingerprints
//!   stop the loop with a visible reason.
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Component, Path};
use std::time::{Duration, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub const MAX_TRANSIENT_RETRIES: u32 = 3;
pub const MAX_RATE_LIMIT_RETRIES: u32 = 15;
pub const MAX_EMPTY_TURN_RETRIES: u32 = 1;
pub const MAX_OPERATIONAL_CHECK_RETRIES: u32 = 1;
pub const MAX_CHECKS_WITHOUT_BUILD: usize = 10;
pub const MAX_STALLED_TURNS: u32 = 2;

/// Why a turn, check or loop stopped (or why a retry is allowed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FailureKind {
    Config,
    Auth,
    Transient,
    RateLimited,
    EmptyTurn,
    CheckOperational,
    NoProgress,
    CheckLimit,
    Other,
}

impl FailureKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Config => "config",
            Self::Auth => "auth",
            Self::Transient => "transient",
            Self::RateLimited => "rate-limited",
            Self::EmptyTurn => "empty-turn",
            Self::CheckOperational => "check-operational",
            Self::NoProgress => "no-progress",
            Self::CheckLimit => "check-limit",
            Self::Other => "other",
        }
    }

    #[allow(dead_code)]
    pub const fn retryable(self) -> bool {
        matches!(self, Self::Transient | Self::RateLimited)
    }

    /// Configuration, authentication, exhausted retries, empty turns, operational check errors
    /// and stagnation must stop the loop; they are not a build failure to refine.
    pub const fn non_refinable(self) -> bool {
        !matches!(self, Self::Other)
    }
}

fn contains_any(lower: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| lower.contains(needle))
}

/// Classifies an agent/task error string into the runtime failure kinds.
pub fn classify_failure(message: &str) -> FailureKind {
    let trimmed = message.trim();
    if trimmed.is_empty() {
        return FailureKind::EmptyTurn;
    }
    let lower = trimmed.to_ascii_lowercase();
    if contains_any(
        &lower,
        &[
            "invalid api key",
            "invalid_api_key",
            "not signed in",
            "sign in again",
            "not logged in",
            "please run /login",
            "login required",
            "authentication",
            "unauthorized",
            "forbidden",
            "oauth token",
            "credential",
            "api key",
            "401",
            "403",
        ],
    ) {
        return FailureKind::Auth;
    }
    if contains_any(
        &lower,
        &[
            "rate limit",
            "rate-limit",
            "ratelimit",
            "too many requests",
            "usage limit",
            "hit your limit",
            "limit is reached",
            "plan's limit",
            "quota exceeded",
            "quota",
            "throttl",
            "overloaded",
            "resets ",
            "429",
        ],
    ) {
        return FailureKind::RateLimited;
    }
    if contains_any(
        &lower,
        &[
            "not configured",
            "no model configured",
            "missing config",
            "invalid config",
            "configuration",
            "unknown provider",
            "no provider",
            "model not found",
            "choose a specialist model",
            "project folder is unavailable",
            "no folder recorded",
            "no cli coding agent",
            "did not start",
            "command not found",
            "no such file or directory",
            "bubblewrap",
            "only available on linux",
            "not found in settings",
            "does not support",
        ],
    ) {
        return FailureKind::Config;
    }
    if contains_any(
        &lower,
        &[
            "empty turn",
            "empty response",
            "returned no output",
            "empty result",
            "no output was returned",
        ],
    ) {
        return FailureKind::EmptyTurn;
    }
    if contains_any(
        &lower,
        &["no progress", "stalled", "did not advance", "unchanged for"],
    ) {
        return FailureKind::NoProgress;
    }
    if is_check_operational(trimmed) {
        return FailureKind::CheckOperational;
    }
    if contains_any(
        &lower,
        &[
            "timed out",
            "timeout",
            "connection reset",
            "connection refused",
            "connection aborted",
            "connection closed",
            "temporarily unavailable",
            "temporary failure",
            "try again",
            "network",
            "unexpected eof",
            "stream error",
            "service unavailable",
            "overloaded",
            "502",
            "503",
            "504",
            "529",
        ],
    ) {
        return FailureKind::Transient;
    }
    FailureKind::Other
}

/// Operational check errors are infrastructure failures (spawn/wait/io), not a failing build.
pub fn is_check_operational(message: &str) -> bool {
    let lower = message.trim().to_ascii_lowercase();
    contains_any(
        &lower,
        &[
            "cannot start the check command",
            "cannot wait for the check command",
            "cannot create check pipe",
            "cannot read check output",
            "cannot capture check output",
            "cannot access the builder workspace",
            "cannot write the builder check artifact",
            "resource temporarily unavailable",
            "text file busy",
            "broken pipe",
            "interrupted system call",
        ],
    )
}

/// Classifies an error raised while starting/running checks. Every `Err` from the check
/// evaluator is infrastructure/setup unless it is explicitly a config/auth failure.
pub fn classify_check_error(message: &str) -> FailureKind {
    let kind = classify_failure(message);
    match kind {
        FailureKind::Config | FailureKind::Auth => kind,
        _ if is_check_operational(message) => FailureKind::CheckOperational,
        FailureKind::Other | FailureKind::CheckOperational => FailureKind::CheckOperational,
        _ => kind,
    }
}

/// A failure string that must not open another refinement round.
pub fn error_is_non_refinable(message: &str) -> bool {
    classify_failure(message).non_refinable()
}

/// Retry/limit policy. Defaults mirror Craft v0.7.0 bounds with bounded exponential waits.
#[derive(Debug, Clone)]
pub struct RetryPolicy {
    pub max_transient_retries: u32,
    pub max_rate_limit_retries: u32,
    pub max_empty_turn_retries: u32,
    pub max_operational_check_retries: u32,
    pub max_checks_without_build: usize,
    pub max_stalled_turns: u32,
    pub transient_base_wait: Duration,
    pub rate_limit_base_wait: Duration,
    pub max_wait: Duration,
    pub max_total_wait: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_transient_retries: MAX_TRANSIENT_RETRIES,
            max_rate_limit_retries: MAX_RATE_LIMIT_RETRIES,
            max_empty_turn_retries: MAX_EMPTY_TURN_RETRIES,
            max_operational_check_retries: MAX_OPERATIONAL_CHECK_RETRIES,
            max_checks_without_build: MAX_CHECKS_WITHOUT_BUILD,
            max_stalled_turns: MAX_STALLED_TURNS,
            transient_base_wait: Duration::from_millis(250),
            rate_limit_base_wait: Duration::from_millis(500),
            max_wait: Duration::from_secs(15),
            max_total_wait: Duration::from_secs(300),
        }
    }
}

impl RetryPolicy {
    fn wait_for(&self, base: Duration, attempt: u32) -> Duration {
        let shift = attempt.saturating_sub(1).min(10);
        let millis = base.as_millis().saturating_mul(1u128 << shift);
        Duration::from_millis(millis.min(self.max_wait.as_millis()) as u64)
    }
}

/// Persisted counters of one loop (pipeline stage or Builder run).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LoopState {
    pub transient_retries: u32,
    pub rate_limit_retries: u32,
    pub empty_turn_retries: u32,
    pub operational_check_retries: u32,
    pub checks_without_build: usize,
    pub stalled_turns: u32,
    pub last_fingerprint: Option<u64>,
    pub waited_ms: u64,
}

impl LoopState {
    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FailureAction {
    Retry {
        kind: FailureKind,
        attempt: u32,
        wait: Duration,
    },
    Fail {
        kind: FailureKind,
        refinable: bool,
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LimitStop {
    pub kind: FailureKind,
    pub message: String,
}

/// One loop's retry/limit bookkeeping.
#[derive(Debug, Clone)]
pub struct RuntimeLimits {
    policy: RetryPolicy,
    state: LoopState,
}

impl Default for RuntimeLimits {
    fn default() -> Self {
        Self::new()
    }
}

impl RuntimeLimits {
    pub fn new() -> Self {
        Self::with_policy(RetryPolicy::default())
    }

    pub fn with_policy(policy: RetryPolicy) -> Self {
        Self {
            policy,
            state: LoopState::default(),
        }
    }

    pub fn from_state(state: LoopState) -> Self {
        Self::from_state_with_policy(state, RetryPolicy::default())
    }

    pub fn from_state_with_policy(state: LoopState, policy: RetryPolicy) -> Self {
        Self { policy, state }
    }


    pub fn state(&self) -> &LoopState {
        &self.state
    }

    fn fail(kind: FailureKind, refinable: bool, reason: impl Into<String>) -> FailureAction {
        FailureAction::Fail {
            kind,
            refinable,
            reason: reason.into(),
        }
    }

    fn retry_bounded(
        &mut self,
        kind: FailureKind,
        base: Duration,
        used: u32,
        max: u32,
        label: &str,
    ) -> FailureAction {
        if used >= max {
            return Self::fail(
                kind,
                false,
                format!("{label} persisted after {max} retries; stopping."),
            );
        }
        let attempt = used + 1;
        let raw_wait = self.policy.wait_for(base, attempt);
        let waited = self.state.waited_ms;
        let budget = u64::try_from(self.policy.max_total_wait.as_millis()).unwrap_or(u64::MAX);
        let remaining = budget.saturating_sub(waited);
        if remaining == 0 {
            return Self::fail(
                kind,
                false,
                format!("{label} retry wait budget exhausted after {used} retries; stopping."),
            );
        }
        let wait_ms = u64::try_from(raw_wait.as_millis())
            .unwrap_or(u64::MAX)
            .min(remaining);
        let wait = Duration::from_millis(wait_ms);
        self.state.waited_ms = waited.saturating_add(wait_ms);
        FailureAction::Retry {
            kind,
            attempt,
            wait,
        }
    }

    /// Applies the retry policy to a classified failure. Callers must only call `on_failure`
    /// once per real failed turn/check (or validate against their own turn budget).
    pub fn on_failure(&mut self, kind: FailureKind) -> FailureAction {
        match kind {
            FailureKind::Config => Self::fail(
                kind,
                false,
                "Configuration failure: fix the configuration before retrying.",
            ),
            FailureKind::Auth => Self::fail(
                kind,
                false,
                "Authentication failure: restore the credentials before retrying.",
            ),
            FailureKind::Transient => {
                let used = self.state.transient_retries;
                let action = self.retry_bounded(
                    kind,
                    self.policy.transient_base_wait,
                    used,
                    self.policy.max_transient_retries,
                    "Transient failure",
                );
                if matches!(action, FailureAction::Retry { .. }) {
                    self.state.transient_retries = used + 1;
                }
                action
            }
            FailureKind::RateLimited => {
                let used = self.state.rate_limit_retries;
                let action = self.retry_bounded(
                    kind,
                    self.policy.rate_limit_base_wait,
                    used,
                    self.policy.max_rate_limit_retries,
                    "Rate limit",
                );
                if matches!(action, FailureAction::Retry { .. }) {
                    self.state.rate_limit_retries = used + 1;
                }
                action
            }
            FailureKind::EmptyTurn => {
                let used = self.state.empty_turn_retries;
                if used >= self.policy.max_empty_turn_retries {
                    return Self::fail(
                        kind,
                        false,
                        format!(
                            "Empty turn persisted after {} retry; stopping.",
                            self.policy.max_empty_turn_retries
                        ),
                    );
                }
                let attempt = used + 1;
                self.state.empty_turn_retries = attempt;
                FailureAction::Retry {
                    kind,
                    attempt,
                    wait: Duration::ZERO,
                }
            }
            FailureKind::CheckOperational => {
                let used = self.state.operational_check_retries;
                if used >= self.policy.max_operational_check_retries {
                    return Self::fail(
                        kind,
                        false,
                        format!(
                            "Operational check failed after {} retry; stopping.",
                            self.policy.max_operational_check_retries
                        ),
                    );
                }
                let attempt = used + 1;
                self.state.operational_check_retries = attempt;
                FailureAction::Retry {
                    kind,
                    attempt,
                    wait: Duration::ZERO,
                }
            }
            FailureKind::NoProgress => Self::fail(
                kind,
                false,
                "No progress: workspace state did not advance; stopping.",
            ),
            FailureKind::CheckLimit => Self::fail(
                kind,
                false,
                "Check limit reached without a functional build; stopping.",
            ),
            FailureKind::Other => Self::fail(kind, true, "Agent failure."),
        }
    }

    /// Records one deterministic check verdict (a report, not an individual claim).
    /// `passed` resets the no-build/stagnation counters; a repeated workspace fingerprint on
    /// failing checks counts as a stalled turn.
    pub fn record_check(
        &mut self,
        passed: bool,
        fingerprint: Option<u64>,
    ) -> Result<(), LimitStop> {
        if passed {
            self.state.checks_without_build = 0;
            self.state.stalled_turns = 0;
            self.state.last_fingerprint = fingerprint;
            return Ok(());
        }
        self.state.checks_without_build += 1;
        if let Some(current) = fingerprint {
            match self.state.last_fingerprint {
                None => {
                    self.state.last_fingerprint = Some(current);
                    self.state.stalled_turns = 0;
                }
                Some(previous) if previous == current => {
                    self.state.stalled_turns += 1;
                }
                Some(_) => {
                    self.state.last_fingerprint = Some(current);
                    self.state.stalled_turns = 0;
                }
            }
        }
        if let Some(current) = fingerprint
            && self.state.last_fingerprint == Some(current)
            && self.state.stalled_turns >= self.policy.max_stalled_turns
        {
            return Err(LimitStop {
                kind: FailureKind::NoProgress,
                message: format!(
                    "Stalled: workspace files did not change across {} consecutive checks without a functional build.",
                    self.state.stalled_turns
                ),
            });
        }
        if self.state.checks_without_build >= self.policy.max_checks_without_build {
            return Err(LimitStop {
                kind: FailureKind::CheckLimit,
                message: format!(
                    "Check limit reached: {} checks without a functional build.",
                    self.state.checks_without_build
                ),
            });
        }
        Ok(())
    }

    /// Resets progress/check counters while preserving retry history (new phase/stage).
    #[allow(dead_code)]
    pub fn reset_progress(&mut self) {
        self.state.checks_without_build = 0;
        self.state.stalled_turns = 0;
        self.state.last_fingerprint = None;
    }
}

fn skipped(relative: &Path, ignored: &[&str]) -> bool {
    relative.components().any(|component| match component {
        Component::Normal(name) => {
            let name = name.to_string_lossy();
            ignored.contains(&name.as_ref())
        }
        _ => false,
    })
}

/// Deterministic fingerprint of a directory tree: relative paths, file kind, length and mtime.
/// `ignored` matches any path component name (for example `.ada-runs` or `.ada`).
pub fn fingerprint_ignoring(root: &Path, ignored: &[&str]) -> u64 {
    if !root.is_dir() {
        return 0;
    }
    let mut rows: Vec<(String, u8, u64, u64, u32)> = Vec::new();
    for entry in walkdir::WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
    {
        if entry.path() == root {
            continue;
        }
        let relative = entry.path().strip_prefix(root).unwrap_or(entry.path());
        if skipped(relative, ignored) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let kind = if meta.is_dir() { 1 } else { 0 };
        let (secs, nanos) = meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map_or((0, 0), |duration| (duration.as_secs(), duration.subsec_nanos()));
        rows.push((
            relative.to_string_lossy().replace('\\', "/"),
            kind,
            meta.len(),
            secs,
            nanos,
        ));
    }
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hasher = DefaultHasher::new();
    for row in rows {
        row.0.hash(&mut hasher);
        row.1.hash(&mut hasher);
        row.2.hash(&mut hasher);
        row.3.hash(&mut hasher);
        row.4.hash(&mut hasher);
    }
    hasher.finish()
}

/// Fingerprint of a Builder workspace, ignoring per-run check artifacts.
pub fn workspace_fingerprint(root: &Path) -> u64 {
    fingerprint_ignoring(root, &[".ada-runs", ".git"])
}

/// Fingerprint of a project folder, ignoring ADA pipeline artifacts and git internals.
pub fn project_fingerprint(root: &Path) -> u64 {
    fingerprint_ignoring(root, &[".ada", ".git", ".ada-selfcheck.sh"])
}

