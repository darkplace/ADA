//! The `services` a plugin declares (phase P7c), ported from `src/main/plugins/usage.ts:35-165`.
//!
//! The legacy attributed resources to a plugin in two halves: the plugin's own process tree (the P3
//! supervisor measures that) and the programs and containers its manifest declares under
//! `services: [{ id, label, process? | container? | composeProject? }]`. This module owns the second
//! half:
//!
//! ```text
//! process          <pattern>  a program or the start of a command line, matched against
//!                             the process table's comm and the basename and arguments of its
//!                             command line, case-insensitively (the legacy
//!                             `${comm} ${command}`.includes(pattern))
//! container        <name>     a Docker container name prefix
//! composeProject   <name>     a `com.docker.compose.project` label
//! ```
//!
//! Process services use the portable process probe (`platform::procs`): Linux reads `/proc`
//! (`stat` for `utime + stime`, `ppid`, `rss` pages and page-size conversion from the OS,
//! `cmdline` for the arguments), macOS reads the base `ps` utility and Windows uses the native
//! Toolhelp32 / process-times / memory APIs. Nothing is elevated, nothing is spawned for the
//! process table, and a process that ends between enumeration and the read is skipped. CPU is a
//! percentage of one core against the previous sample, as P3 measures it; the first sample is
//! zero because nothing was measured yet.
//!
//! Docker services (`container` and/or `composeProject`) perform a read-only query using
//! `docker ps --no-trunc` + `docker stats --no-stream` (bounded by [`DOCKER_QUERY_TIMEOUT`]). When
//! `docker` is missing or the daemon is stopped, Docker services return
//! `{ running: false, count: 0, reason: Some(...) }` without affecting process services.
//!
//! A plugin whose services declare none of the three has nothing to measure; it is reported as a
//! non-running Docker service with a reason instead of matching every container on the machine.
//!
//! Blocking: process-table reads and read-only Docker queries. [`Services::usage`] is called from
//! the `plugins.usage` worker thread, never from the event thread.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use ada_domain::PluginService;
use serde::Serialize;

use crate::platform::procs::{self, CPU_TICKS_PER_SECOND, ProcessRow};
use crate::workspace::{DockerOutput, DockerRunError, run_docker_command, trim_reason};

/// Bounded timeout for read-only Docker CLI queries (`docker ps` and `docker stats`).
pub const DOCKER_QUERY_TIMEOUT: Duration = Duration::from_secs(3);
/// The neutral reason when the OS process table itself cannot be read; the text never names an
/// OS mechanism or a single-platform restriction.
pub const PROCESS_TABLE_UNAVAILABLE_REASON: &str =
    "process list is not readable on this system";

const DOCKER_PS_FORMAT: &str = "{{.ID}}\t{{.Names}}\t{{.Label \"com.docker.compose.project\"}}";
const DOCKER_STATS_FORMAT: &str = "{{.ID}}\t{{.CPUPerc}}\t{{.MemUsage}}";

/// Injectable read-only Docker command executor (production uses [`run_docker_command`]).
pub type DockerRunner =
    Arc<dyn Fn(&[&str], Duration) -> Result<DockerOutput, DockerRunError> + Send + Sync>;

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One declared service as the usage report shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceUsage {
    pub id: String,
    pub label: String,
    /// `"process"` or `"docker"`.
    pub kind: &'static str,
    pub running: bool,
    /// Matching processes or running Docker containers.
    pub count: usize,
    /// Percent of one core summed over the matches.
    pub cpu: f32,
    /// Resident set size / Docker memory usage summed over the matches, in MiB.
    pub memory_mb: f32,
    /// Why a service cannot be measured (for example, Docker CLI missing or daemon stopped).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone)]
struct DockerContainer {
    id: String,
    name: String,
    project: String,
    cpu: f64,
    memory_mb: f64,
}

struct DockerSnapshot {
    containers: Vec<DockerContainer>,
    error: Option<String>,
}

/// The service probe: an optional fixture `/proc` root, the previous CPU sample, and the Docker
/// runner.
pub struct Services {
    root: Option<PathBuf>,
    previous: Mutex<HashMap<u32, (u64, Instant)>>,
    docker: DockerRunner,
}

impl fmt::Debug for Services {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Services")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl Default for Services {
    fn default() -> Self {
        Self::new()
    }
}

impl Services {
    /// The portable process table of the running OS and the real read-only `docker` CLI.
    pub fn new() -> Self {
        Self::with_optional_root_and_docker(None, Arc::new(run_docker_command))
    }

    /// A test seam: a fixture directory laid out like `/proc` (`<pid>/stat`, `<pid>/cmdline`).
    pub fn with_proc_root(root: impl Into<PathBuf>) -> Self {
        Self::with_proc_and_docker(root, Arc::new(run_docker_command))
    }

    /// A test seam with both a fixture `/proc` root and an injectable Docker command runner.
    pub fn with_proc_and_docker(root: impl Into<PathBuf>, docker: DockerRunner) -> Self {
        Self::with_optional_root_and_docker(Some(root.into()), docker)
    }

    fn with_optional_root_and_docker(root: Option<PathBuf>, docker: DockerRunner) -> Self {
        Self {
            root,
            previous: Mutex::default(),
            docker,
        }
    }

    /// Every declared service with its current state, in manifest order. CPU is measured against
    /// the previous call for process services, so a first call reports zero.
    pub fn usage(&self, services: &[PluginService]) -> Vec<ServiceUsage> {
        if services.is_empty() {
            return Vec::new();
        }
        let rows = self.rows();
        let now = Instant::now();
        let mut next = HashMap::with_capacity(rows.as_ref().map_or(0, Vec::len));
        if let Some(rows) = &rows {
            for row in rows {
                if let Some(ticks) = row.cpu_ticks {
                    next.insert(row.pid, (ticks, now));
                }
            }
        }

        let needs_docker = services.iter().any(has_docker_filter);
        let docker_snapshot = if needs_docker {
            query_docker(services, &self.docker)
        } else {
            DockerSnapshot {
                containers: Vec::new(),
                error: None,
            }
        };

        let mut last = locked(&self.previous);
        let processes_supported = rows.is_some();
        let process_rows = rows.as_deref().unwrap_or(&[]);
        let out = services
            .iter()
            .map(|service| match service.process.as_deref() {
                Some(_) if !processes_supported => ServiceUsage {
                    id: service.id.clone(),
                    label: service.label.clone(),
                    kind: "process",
                    running: false,
                    count: 0,
                    cpu: 0.0,
                    memory_mb: 0.0,
                    reason: Some(PROCESS_TABLE_UNAVAILABLE_REASON.into()),
                },
                Some(_) => process_usage(service, process_rows, &last, now),
                None => docker_usage(service, &docker_snapshot),
            })
            .collect();
        *last = next;
        out
    }

    /// One snapshot of the process table: the portable OS probe, or the fixture directory when
    /// the test seam supplied one. `None` means the table could not be read at all.
    fn rows(&self) -> Option<Vec<ProcessRow>> {
        match &self.root {
            Some(root) => procs::read_proc_table(root),
            None => procs::process_table(),
        }
    }
}

fn has_docker_filter(service: &PluginService) -> bool {
    service.process.is_none()
        && (service
            .container
            .as_deref()
            .is_some_and(|c| !c.trim().is_empty())
            || service
                .compose_project
                .as_deref()
                .is_some_and(|p| !p.trim().is_empty()))
}

fn container_matches(service: &PluginService, container: &DockerContainer) -> bool {
    if !has_docker_filter(service) {
        return false;
    }
    if let Some(prefix) = service.container.as_deref().map(str::trim).filter(|s| !s.is_empty())
        && !container.name.starts_with(prefix)
    {
        return false;
    }
    if let Some(project) = service
        .compose_project
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && container.project != project
    {
        return false;
    }
    true
}

fn query_docker(services: &[PluginService], runner: &DockerRunner) -> DockerSnapshot {
    let ps_args = ["ps", "--no-trunc", "--format", DOCKER_PS_FORMAT];
    let ps_out = match runner(&ps_args, DOCKER_QUERY_TIMEOUT) {
        Ok(out) if out.success => out,
        Ok(out) => {
            let detail = if !out.stderr.trim().is_empty() {
                &out.stderr
            } else {
                &out.stdout
            };
            return DockerSnapshot {
                containers: Vec::new(),
                error: Some(trim_reason(detail, "docker daemon is not running")),
            };
        }
        Err(DockerRunError::NotFound) => {
            return DockerSnapshot {
                containers: Vec::new(),
                error: Some("docker CLI not found".into()),
            };
        }
        Err(DockerRunError::Timeout) => {
            return DockerSnapshot {
                containers: Vec::new(),
                error: Some(format!(
                    "docker ps timed out after {} s",
                    DOCKER_QUERY_TIMEOUT.as_secs()
                )),
            };
        }
        Err(DockerRunError::Io(message)) => {
            return DockerSnapshot {
                containers: Vec::new(),
                error: Some(trim_reason(&message, "docker ps failed")),
            };
        }
    };

    let mut containers: Vec<DockerContainer> = ps_out
        .stdout
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .filter_map(|line| {
            let mut cols = line.split('\t');
            let id = cols.next()?.trim();
            let name = cols.next()?.trim();
            let project = cols.next().unwrap_or("").trim();
            if id.is_empty() || name.is_empty() {
                return None;
            }
            Some(DockerContainer {
                id: id.to_owned(),
                name: name.to_owned(),
                project: project.to_owned(),
                cpu: 0.0,
                memory_mb: 0.0,
            })
        })
        .collect();

    // Only query `docker stats` for containers that actually match at least one declared service.
    let mut matched_ids: Vec<String> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for container in &containers {
        if services.iter().any(|svc| container_matches(svc, container))
            && seen.insert(container.id.as_str())
        {
            matched_ids.push(container.id.clone());
        }
    }

    if matched_ids.is_empty() {
        return DockerSnapshot {
            containers,
            error: None,
        };
    }

    let mut stats_args: Vec<&str> = Vec::with_capacity(4 + matched_ids.len());
    stats_args.extend_from_slice(&["stats", "--no-stream", "--format", DOCKER_STATS_FORMAT]);
    for id in &matched_ids {
        stats_args.push(id.as_str());
    }

    let stats_out = match runner(&stats_args, DOCKER_QUERY_TIMEOUT) {
        Ok(out) if out.success => out,
        Ok(out) => {
            let detail = if !out.stderr.trim().is_empty() {
                &out.stderr
            } else {
                &out.stdout
            };
            return DockerSnapshot {
                containers,
                error: Some(trim_reason(detail, "docker stats failed")),
            };
        }
        Err(DockerRunError::NotFound) => {
            return DockerSnapshot {
                containers,
                error: Some("docker CLI not found".into()),
            };
        }
        Err(DockerRunError::Timeout) => {
            return DockerSnapshot {
                containers,
                error: Some(format!(
                    "docker stats timed out after {} s",
                    DOCKER_QUERY_TIMEOUT.as_secs()
                )),
            };
        }
        Err(DockerRunError::Io(message)) => {
            return DockerSnapshot {
                containers,
                error: Some(trim_reason(&message, "docker stats failed")),
            };
        }
    };

    for line in stats_out.stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut cols = trimmed.split('\t');
        let Some(stat_id) = cols.next().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let cpu_str = cols.next().unwrap_or("");
        let mem_str = cols.next().unwrap_or("");
        let cpu = parse_docker_cpu(cpu_str);
        let mem_used = mem_str.split('/').next().unwrap_or("");
        let memory_mb = parse_docker_memory(mem_used);
        if let Some(container) = containers.iter_mut().find(|c| {
            c.id == stat_id || c.id.starts_with(stat_id) || stat_id.starts_with(&c.id)
        }) {
            container.cpu = cpu;
            container.memory_mb = memory_mb;
        }
    }

    DockerSnapshot {
        containers,
        error: None,
    }
}

/// Parses a `docker stats` CPU percentage such as `0.45%`.
pub fn parse_docker_cpu(value: &str) -> f64 {
    let cleaned = value.trim().trim_end_matches('%').trim();
    match cleaned.parse::<f64>() {
        Ok(amount) if amount.is_finite() && amount >= 0.0 => (amount * 10.0).round() / 10.0,
        _ => 0.0,
    }
}

/// Parses a Docker byte size such as `123.4MiB` or `1.5GiB` into MiB (legacy `parseDockerMemory`).
pub fn parse_docker_memory(value: &str) -> f64 {
    let trimmed = value.trim();
    let num_end = trimmed
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(trimmed.len());
    let num_str = &trimmed[..num_end];
    let unit = trimmed[num_end..].trim().to_ascii_lowercase();
    let Ok(amount) = num_str.parse::<f64>() else {
        return 0.0;
    };
    if !amount.is_finite() || amount < 0.0 || unit.is_empty() {
        return 0.0;
    }
    let power: i32 = if unit.starts_with('k') {
        1
    } else if unit.starts_with('m') {
        2
    } else if unit.starts_with('g') {
        3
    } else if unit.starts_with('t') {
        4
    } else if unit.starts_with('p') {
        5
    } else if unit == "b" {
        0
    } else {
        return 0.0;
    };
    let bytes = amount * 1024f64.powi(power);
    let mib = bytes / (1024.0 * 1024.0);
    (mib * 10.0).round() / 10.0
}

/// Whether a declared pattern names this process. Pure, so the matcher is tested without `/proc`.
pub fn process_matches(pattern: &str, comm: &str, command: &str) -> bool {
    let pattern = pattern.trim().to_lowercase();
    if pattern.is_empty() {
        return false;
    }
    format!("{comm} {command}").to_lowercase().contains(&pattern)
}

fn process_usage(
    service: &PluginService,
    rows: &[ProcessRow],
    previous: &HashMap<u32, (u64, Instant)>,
    now: Instant,
) -> ServiceUsage {
    let pattern = service.process.as_deref().unwrap_or_default();
    let matched: Vec<&ProcessRow> = rows
        .iter()
        .filter(|row| process_matches(pattern, &row.comm, &row.command))
        .collect();
    let mut cpu = 0.0;
    let mut kb = 0;
    for row in &matched {
        kb += row.rss_kb.unwrap_or(0);
        if let (Some(ticks), Some((old_ticks, at))) = (row.cpu_ticks, previous.get(&row.pid)) {
            let seconds = now.duration_since(*at).as_secs_f64();
            if seconds > 0.0 && ticks >= *old_ticks {
                cpu += ((ticks - old_ticks) as f64 / CPU_TICKS_PER_SECOND / seconds) * 100.0;
            }
        }
    }
    ServiceUsage {
        id: service.id.clone(),
        label: service.label.clone(),
        kind: "process",
        running: !matched.is_empty(),
        count: matched.len(),
        cpu: round1(cpu),
        memory_mb: round1(kb as f64 / 1024.0),
        reason: None,
    }
}

fn docker_usage(service: &PluginService, snapshot: &DockerSnapshot) -> ServiceUsage {
    if !has_docker_filter(service) {
        return ServiceUsage {
            id: service.id.clone(),
            label: service.label.clone(),
            kind: "docker",
            running: false,
            count: 0,
            cpu: 0.0,
            memory_mb: 0.0,
            reason: Some("service declares no container or composeProject".into()),
        };
    }

    let matched: Vec<&DockerContainer> = snapshot
        .containers
        .iter()
        .filter(|container| container_matches(service, container))
        .collect();
    let cpu: f64 = matched.iter().map(|c| c.cpu).sum();
    let memory_mb: f64 = matched.iter().map(|c| c.memory_mb).sum();
    let count = matched.len();

    ServiceUsage {
        id: service.id.clone(),
        label: service.label.clone(),
        kind: "docker",
        running: count > 0,
        count,
        cpu: round1(cpu),
        memory_mb: round1(memory_mb),
        reason: snapshot.error.clone(),
    }
}

fn round1(value: f64) -> f32 {
    ((value * 10.0).round() / 10.0) as f32
}
