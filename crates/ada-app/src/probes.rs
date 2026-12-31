//! Shell-only system metrics and provider balance. Secrets never cross the event boundary.
use ada_store::{Keyring, KeyringError};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

pub const SYSTEM: &str = "ada.system.probe";
pub const USAGE: &str = "ada.usage.probe";

#[derive(Default)]
pub struct Probes {
    cpu: Arc<Mutex<Option<(u64, u64)>>>,
    processes: Arc<Mutex<ProcessSamples>>,
    system_busy: Arc<AtomicBool>,
    usage_busy: Arc<AtomicBool>,
    quota_busy: Arc<AtomicBool>,
    quotas: Arc<crate::quota::Quotas>,
}

// RAII also releases the slot if an injected probe panics.
struct Flight(Arc<AtomicBool>);
impl Drop for Flight {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl Probes {
    pub fn start(
        &self,
        action: &'static str,
        provider: String,
        settings: serde_json::Value,
        ring: Result<Arc<dyn Keyring>, KeyringError>,
        credential_store: crate::providers::CredentialStore,
        ledger: Option<Value>,
        deliver: impl FnOnce(Value) + Send + 'static,
    ) -> bool {
        let busy = if action == SYSTEM {
            &self.system_busy
        } else {
            &self.usage_busy
        };
        if busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return false;
        }
        let flight = Flight(busy.clone());
        let cpu = self.cpu.clone();
        let processes = self.processes.clone();
        std::thread::Builder::new().name(action.into()).spawn(move || {
            let _flight = flight;
            let value = if action == SYSTEM {
                let mut cpu_value = {
                    let mut previous = cpu.lock().unwrap_or_else(|e| e.into_inner());
                    crate::platform::sys::cpu_metrics(&mut previous)
                        .map(cpu_metrics_json)
                        .unwrap_or(Value::Null)
                };
                if cpu_value.is_object() {
                    cpu_value["load"] = json!(crate::platform::sys::load_average());
                }
                let memory_value = crate::platform::sys::memory_metrics()
                    .map(memory_json)
                    .unwrap_or(Value::Null);
                let (gpus, gpu_processes) = system_gpus();
                let (app, process_rows) = system_processes(
                    std::process::id(),
                    &mut processes.lock().unwrap_or_else(|e| e.into_inner()),
                    &gpu_processes,
                );
                let host = crate::platform::sys::hostname();
                json!({"at": now_ms(), "hostname": host, "cpu": cpu_value, "memory": memory_value, "self": app, "processes": process_rows, "gpus": gpus})
            } else {
                let ring_ref = ring.as_ref().ok().map(|ring| ring.as_ref());
                let key = |id: &str| {
                    crate::providers::resolve_credential(
                        &settings,
                        ring_ref,
                        id,
                        &crate::providers::KeySources::live(),
                    )
                };
                usage(
                    &provider,
                    || key(&provider),
                    credits,
                    ledger,
                    Some(&credential_store),
                )
            };
            deliver(value);
        }).is_ok()
    }

    /// The provider quotas ride their own probe: each one may wait its CLI or its API for up to
    /// thirty seconds, and the ledger must never wait behind them (rule 45). The answer is cached
    /// per provider, so opening the panel again inside five minutes costs nothing.
    pub fn start_quotas(
        &self,
        settings: serde_json::Value,
        ring: Result<Arc<dyn Keyring>, KeyringError>,
        credential_store: crate::providers::CredentialStore,
        deliver: impl FnOnce(Value) + Send + 'static,
    ) -> bool {
        if self
            .quota_busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return false;
        }
        let flight = Flight(self.quota_busy.clone());
        let quotas = self.quotas.clone();
        std::thread::Builder::new()
            .name(crate::quota::PROBE.into())
            .spawn(move || {
                let _flight = flight;
                let key_ring = ring.clone();
                let key = move |provider: &str| {
                    crate::providers::resolve_credential(
                        &settings,
                        key_ring.as_ref().ok().map(|ring| ring.as_ref()),
                        provider,
                        &crate::providers::KeySources::live(),
                    )
                };
                let io = crate::quota::Io::real(
                    crate::quota::now_ms(),
                    Some(credential_store),
                    Box::new(key),
                );
                deliver(quotas.probe(&io));
            })
            .is_ok()
    }
}

#[derive(Default)]
struct ProcessSamples {
    total: Option<u64>,
    ticks: HashMap<u32, (u64, u64)>,
}

struct Process {
    pid: u32,
    parent: u32,
    ticks: u64,
    start: u64,
    name: String,
    command: String,
    kind: &'static str,
    memory: Option<f64>,
    gpu_mb: Option<u64>,
    ada_mcp: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProcessRow {
    pub pid: u32,
    pub kind: &'static str,
    pub name: String,
    pub origin: &'static str,
    pub command: String,
    pub cpu: Option<f64>,
    #[serde(rename = "memoryMb")]
    pub memory_mb: Option<f64>,
    #[serde(rename = "gpuMb", skip_serializing_if = "Option::is_none")]
    pub gpu_mb: Option<u64>,
}

fn read_process(root: &Path, entry: &str, pid: u32, app: bool) -> Option<Process> {
    let dir = root.join(entry);
    let stat = std::fs::read_to_string(dir.join("stat")).ok()?;
    // comm may contain spaces and closing parentheses; fields follow the last ')'.
    let end = stat.rfind(')')?;
    let fields: Vec<_> = stat[end + 1..].split_whitespace().collect();
    let number = |i: usize| fields.get(i)?.parse::<u64>().ok();
    let cmd = std::fs::read(dir.join("cmdline")).unwrap_or_default();
    let command = String::from_utf8_lossy(&cmd)
        .replace('\0', " ")
        .trim()
        .chars()
        .take(200)
        .collect();
    let args: Vec<_> = cmd
        .split(|b| *b == 0)
        .filter_map(|s| std::str::from_utf8(s).ok())
        .collect();
    let kind = if app {
        "app"
    } else {
        args.iter()
            .find_map(|arg| {
                if Path::new(arg).components().any(|c| {
                    c.as_os_str()
                        .to_str()
                        .is_some_and(|s| s.eq_ignore_ascii_case("comfyui"))
                }) {
                    return Some("comfy");
                }
                let name = Path::new(arg).file_name()?.to_str()?.to_ascii_lowercase();
                match name.as_str() {
                    "ada" => Some("app"),
                    "nsh" => Some("shell"),
                    "comfyui" | "comfyui.py" => Some("comfy"),
                    _ => None,
                }
            })
            .unwrap_or("other")
    };
    let name = args
        .first()
        .and_then(|s| Path::new(s).file_name())
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| stat[stat.find('(').unwrap_or(0) + 1..end].to_owned());
    let memory = read_memory_mb(&dir);
    let ada_mcp = args.first().is_some_and(|exe| {
        Path::new(exe)
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("ada"))
    }) && args.iter().any(|arg| *arg == "--mcp");
    let gpu_mb = read_proc_fdinfo_vram_mb(&dir);
    Some(Process {
        pid,
        parent: number(1)?.try_into().ok()?,
        ticks: number(11)?.checked_add(number(12)?)?,
        start: number(19)?,
        name,
        command,
        kind,
        memory,
        gpu_mb,
        ada_mcp,
    })
}

fn read_memory_mb(dir: &Path) -> Option<f64> {
    let pss = std::fs::read_to_string(dir.join("smaps_rollup"))
        .ok()
        .and_then(|text| {
            text.lines().find_map(|line| {
                line.strip_prefix("Pss:")?
                    .split_whitespace()
                    .next()?
                    .parse::<u64>()
                    .ok()
            })
        });
    let rss = || {
        std::fs::read_to_string(dir.join("status"))
            .ok()
            .and_then(|text| {
                text.lines().find_map(|line| {
                    line.strip_prefix("VmRSS:")?
                        .split_whitespace()
                        .next()?
                        .parse::<u64>()
                        .ok()
                })
            })
    };
    pss.or_else(rss).map(|kb| kb as f64 / 1024.0)
}

fn read_proc_fdinfo_vram_mb(proc_dir: &Path) -> Option<u64> {
    let entries = std::fs::read_dir(proc_dir.join("fdinfo")).ok()?;
    let mut max_bytes = 0u64;
    for entry in entries.flatten().take(128) {
        let Ok(text) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        if let Some(bytes) = parse_fdinfo_vram_bytes(&text) {
            max_bytes = max_bytes.max(bytes);
        }
    }
    let mb = (max_bytes + 512 * 1024) / (1024 * 1024);
    (mb > 0).then_some(mb)
}

fn parse_fdinfo_vram_bytes(text: &str) -> Option<u64> {
    for line in text.lines() {
        let Some(rest) = line.strip_prefix("drm-memory-vram:") else {
            continue;
        };
        let mut parts = rest.split_whitespace();
        let amount = parts.next()?.parse::<u64>().ok()?;
        let unit = parts.next().unwrap_or("B").to_ascii_lowercase();
        let bytes = match unit.as_str() {
            "kib" | "kb" => amount.saturating_mul(1024),
            "mib" | "mb" => amount.saturating_mul(1024 * 1024),
            "gib" | "gb" => amount.saturating_mul(1024 * 1024 * 1024),
            "b" | "" => amount,
            _ => continue,
        };
        if bytes > 0 {
            return Some(bytes);
        }
    }
    None
}


fn process_probe_with_gpu(
    root: &Path,
    app_pid: u32,
    previous: &mut ProcessSamples,
    gpu_processes: &HashMap<u32, u64>,
) -> (Value, Vec<Value>) {
    let total = std::fs::read_to_string(root.join("stat"))
        .ok()
        .and_then(|s| {
            let line = s.lines().find(|l| l.starts_with("cpu "))?;
            line.split_whitespace()
                .skip(1)
                .take(8)
                .map(str::parse::<u64>)
                .collect::<Result<Vec<_>, _>>()
                .ok()
                .filter(|v| v.len() >= 4)
                .map(|v| v.iter().sum::<u64>())
        });
    let elapsed = total
        .zip(previous.total)
        .and_then(|(now, old)| now.checked_sub(old))
        .filter(|n| *n > 0);
    let mut all: Vec<_> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|e| {
            let entry = e.file_name().into_string().ok()?;
            let pid = entry.parse::<u32>().ok()?;
            read_process(root, &entry, pid, pid == app_pid)
        })
        .collect();
    let mut owned = HashSet::from([app_pid]);
    loop {
        let before = owned.len();
        for p in &all {
            if owned.contains(&p.parent) {
                owned.insert(p.pid);
            }
        }
        if before == owned.len() {
            break;
        }
    }
    for process in &mut all {
        if process.ada_mcp && !owned.contains(&process.pid) {
            process.kind = "other";
        }
    }
    let app = read_process(root, "self", app_pid, true);
    let mut samples = HashMap::new();
    let mut measure_cpu = |p: &Process| -> Option<f64> {
        let cpu = previous
            .ticks
            .get(&p.pid)
            .filter(|(start, _)| *start == p.start)
            .and_then(|(_, old)| p.ticks.checked_sub(*old))
            .zip(elapsed)
            .map(|(ticks, total)| (ticks as f64 / total as f64 * 100.0).min(100.0));
        samples.insert(p.pid, (p.start, p.ticks));
        cpu
    };
    all.retain(|p| owned.contains(&p.pid) || p.kind != "other" || p.ada_mcp);
    all.sort_by(|a, b| {
        b.memory
            .unwrap_or(0.0)
            .total_cmp(&a.memory.unwrap_or(0.0))
            .then(a.pid.cmp(&b.pid))
    });
    let mut processes: Vec<_> = all
        .iter()
        .map(|p| {
            let cpu = measure_cpu(p);
            let gpu_mb = gpu_processes
                .get(&p.pid)
                .copied()
                .filter(|v| *v > 0)
                .or(p.gpu_mb);
            let row = ProcessRow {
                pid: p.pid,
                kind: p.kind,
                name: p.name.clone(),
                origin: if owned.contains(&p.pid) { "app" } else { "service" },
                command: p.command.clone(),
                cpu,
                memory_mb: p.memory,
                gpu_mb,
            };
            serde_json::to_value(row).unwrap_or(Value::Null)
        })
        .collect();
    processes.truncate(50);
    let mut app = app
        .as_ref()
        .map(|p| {
            let cpu = measure_cpu(p);
            json!({"cpu": cpu, "memoryMb": p.memory})
        })
        .unwrap_or_else(|| json!({"cpu": null, "memoryMb": null}));
    app["count"] = json!(owned.len());
    previous.total = total;
    previous.ticks = samples;
    (app, processes)
}

fn cpu_metrics_json(metrics: crate::platform::sys::CpuMetrics) -> Value {
    json!({"usage": metrics.usage, "cores": metrics.cores})
}

fn memory_json(metrics: crate::platform::sys::MemoryMetrics) -> Value {
    let mut value = json!({
        "used": metrics.used,
        "total": metrics.total,
        "free": metrics.free,
    });
    if let Some(app) = metrics.app {
        value["app"] = json!(app);
    }
    if let Some(wired) = metrics.wired {
        value["wired"] = json!(wired);
    }
    if let Some(compressed) = metrics.compressed {
        value["compressed"] = json!(compressed);
    }
    value
}

/// Last component of an executable path, accepting both POSIX `/` and Windows `\` separators so
/// Windows names classify correctly when the pure tests run on Linux.
fn path_basename(arg: &str) -> Option<&str> {
    arg.rsplit(['/', '\\']).next().filter(|name| !name.is_empty())
}

fn classify_process_name(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    let trimmed = lower.strip_suffix(".exe").unwrap_or(&lower);
    match trimmed {
        "ada" => Some("app"),
        "nsh" => Some("shell"),
        "comfyui" | "comfyui.py" => Some("comfy"),
        _ => None,
    }
}

fn classify_entry_tokens(executable: &str, tokens: &[&str], app: bool) -> &'static str {
    if app {
        return "app";
    }
    let classify_arg = |arg: &str| -> Option<&'static str> {
        if arg
            .split(['/', '\\'])
            .any(|segment| segment.eq_ignore_ascii_case("comfyui"))
        {
            return Some("comfy");
        }
        classify_process_name(path_basename(arg)?)
    };
    classify_arg(executable)
        .or_else(|| tokens.iter().find_map(|arg| classify_arg(arg)))
        .unwrap_or("other")
}

fn entry_ada_mcp(executable: &str, tokens: &[&str]) -> bool {
    let is_ada = |path: &str| {
        path_basename(path).is_some_and(|name| {
            let lower = name.to_ascii_lowercase();
            lower == "ada" || lower == "ada.exe"
        })
    };
    let first = tokens.first().copied().unwrap_or(executable);
    (is_ada(first) || is_ada(executable)) && tokens.iter().any(|token| *token == "--mcp")
}

fn entry_name(executable: &str, command: &str) -> String {
    let from_exe = path_basename(executable)
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    let from_command = command
        .split_whitespace()
        .next()
        .and_then(path_basename)
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    from_exe
        .or(from_command)
        .unwrap_or_else(|| executable.trim().to_owned())
}

fn process_probe_from_entries(
    entries: &[crate::platform::sys::SystemProcess],
    app_pid: u32,
) -> (Value, Vec<Value>) {
    struct EntryRow {
        pid: u32,
        parent: u32,
        cpu: Option<f64>,
        memory: Option<f64>,
        name: String,
        command: String,
        kind: &'static str,
        ada_mcp: bool,
    }
    let mut all: Vec<EntryRow> = entries
        .iter()
        .map(|entry| {
            let tokens: Vec<&str> = entry.command.split_whitespace().collect();
            let kind = classify_entry_tokens(&entry.executable, &tokens, entry.pid == app_pid);
            let ada_mcp = entry_ada_mcp(&entry.executable, &tokens);
            let command: String = entry.command.trim().chars().take(200).collect();
            EntryRow {
                pid: entry.pid,
                parent: entry.parent,
                cpu: entry
                    .cpu
                    .filter(|value| value.is_finite() && *value >= 0.0),
                memory: entry.rss_kb.map(|kb| kb as f64 / 1024.0),
                name: entry_name(&entry.executable, &entry.command),
                command,
                kind,
                ada_mcp,
            }
        })
        .collect();
    let mut owned = HashSet::from([app_pid]);
    loop {
        let before = owned.len();
        for row in &all {
            if owned.contains(&row.parent) {
                owned.insert(row.pid);
            }
        }
        if before == owned.len() {
            break;
        }
    }
    for row in &mut all {
        if row.ada_mcp && !owned.contains(&row.pid) {
            row.kind = "other";
        }
    }
    let has_app = all.iter().any(|row| row.pid == app_pid);
    all.retain(|row| owned.contains(&row.pid) || row.kind != "other" || row.ada_mcp);
    all.sort_by(|a, b| {
        b.memory
            .unwrap_or(0.0)
            .total_cmp(&a.memory.unwrap_or(0.0))
            .then(a.pid.cmp(&b.pid))
    });
    let mut rows: Vec<Value> = all
        .iter()
        .map(|row| {
            let value = ProcessRow {
                pid: row.pid,
                kind: row.kind,
                name: row.name.clone(),
                origin: if owned.contains(&row.pid) {
                    "app"
                } else {
                    "service"
                },
                command: row.command.clone(),
                cpu: row.cpu,
                memory_mb: row.memory,
                gpu_mb: None,
            };
            serde_json::to_value(value).unwrap_or(Value::Null)
        })
        .collect();
    rows.truncate(50);
    let mut app = all
        .iter()
        .find(|row| row.pid == app_pid)
        .map(|row| json!({"cpu": row.cpu, "memoryMb": row.memory}))
        .unwrap_or_else(|| json!({"cpu": null, "memoryMb": null}));
    app["count"] = if has_app {
        json!(owned.len())
    } else {
        json!(null)
    };
    (app, rows)
}

fn system_processes(
    app_pid: u32,
    previous: &mut ProcessSamples,
    gpu_processes: &HashMap<u32, u64>,
) -> (Value, Vec<Value>) {
    if let Some(root) = crate::platform::sys::proc_root() {
        return process_probe_with_gpu(root, app_pid, previous, gpu_processes);
    }
    match crate::platform::sys::processes() {
        Some(entries) => process_probe_from_entries(&entries, app_pid),
        None => (
            json!({"cpu": null, "memoryMb": null, "count": null}),
            Vec::new(),
        ),
    }
}

fn now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}





fn gpu_row_from_reading(reading: &crate::assets::GpuReading) -> Option<Value> {
    if !reading.available {
        return None;
    }
    let bytes = |mib: Option<f64>| mib.map(|value| (value * 1048576.0).round());
    Some(json!({
        "name": reading.name,
        "utilization": reading.utilization,
        "memoryUsed": bytes(reading.used_mib),
        "memoryTotal": bytes(reading.total_mib),
        "memoryFree": bytes(reading.free_mib),
        "temperature": reading.temperature,
        "backend": reading.backend,
        "unified": reading.unified,
        "detail": reading.detail,
        "platform": reading.platform,
    }))
}

fn gpu_rows_from_report(report: &crate::assets::GpuReport) -> Vec<Value> {
    report
        .adapters
        .iter()
        .filter_map(gpu_row_from_reading)
        .collect()
}

const OPTIONAL_COMPUTE_APP_QUERIES: [(&str, &[&str]); 1] = [(
    "nvidia-smi",
    &[
        "--query-compute-apps=pid,used_memory",
        "--format=csv,noheader,nounits",
    ],
)];

fn resolve_gpu_process_tool(program: &str) -> Option<std::path::PathBuf> {
    crate::platform::desktop::resolve_existing_opener(program).or_else(|| {
        let system = Path::new("/usr/sbin").join(program);
        system.is_file().then_some(system)
    })
}

/// Optional per-process GPU memory from whichever compute-app tool is actually present. Absence
/// of a tool is normal and yields an empty map; DRM fdinfo still reports per-process VRAM.
fn gpu_process_memory_from_tools() -> HashMap<u32, u64> {
    let mut out = HashMap::new();
    for (tool, args) in OPTIONAL_COMPUTE_APP_QUERIES {
        let Some(path) = resolve_gpu_process_tool(tool) else {
            continue;
        };
        let program = path.display().to_string();
        let Ok(output) = crate::assets::run_process(&program, args, crate::assets::SMI_TIMEOUT)
        else {
            continue;
        };
        for (pid, used_mb) in parse_gpu_processes(&output) {
            out.entry(pid)
                .and_modify(|current: &mut u64| *current = (*current).max(used_mb))
                .or_insert(used_mb);
        }
    }
    out
}


fn parse_gpu_processes(text: &str) -> HashMap<u32, u64> {
    let mut out = HashMap::new();
    for line in text.lines() {
        let mut parts = line.split(',').map(str::trim);
        let Some(pid_str) = parts.next() else {
            continue;
        };
        let Some(used_str) = parts.next() else {
            continue;
        };
        if parts.next().is_some() {
            continue;
        }
        let Ok(pid) = pid_str.parse::<u32>() else {
            continue;
        };
        if pid == 0 {
            continue;
        }
        let Some(used_mb) = used_str
            .parse::<u64>()
            .ok()
            .or_else(|| {
                used_str
                    .parse::<f64>()
                    .ok()
                    .filter(|value| value.is_finite() && *value >= 0.0)
                    .map(|value| value.round() as u64)
            })
            .filter(|value| *value > 0)
        else {
            continue;
        };
        *out.entry(pid).or_insert(0) += used_mb;
    }
    out
}

/// The System panel's GPU rows all come from the shared neutral multi-adapter probe (the same
/// readings as the Assets GPU card), with one row per real adapter and the optional utilization or
/// temperature only when a present tool reported them. Per-process GPU memory combines DRM fdinfo
/// with whichever optional compute-app query is available; no vendor tool is required.
fn system_gpus() -> (Vec<Value>, HashMap<u32, u64>) {
    let report = crate::assets::system_gpu_report();
    let processes = if report.available() {
        gpu_process_memory_from_tools()
    } else {
        HashMap::new()
    };
    (gpu_rows_from_report(&report), processes)
}

fn record_credential(
    store: Option<&crate::providers::CredentialStore>,
    provider: &str,
    credential: &crate::providers::ResolvedCredential,
    accepted: bool,
) {
    let Some(store) = store else { return };
    let fingerprint = crate::providers::credential_fingerprint(
        provider,
        credential.source,
        &credential.value,
    );
    if accepted {
        store.mark_accepted(provider, credential.source, fingerprint);
    } else {
        store.mark_rejected(provider, credential.source, fingerprint);
    }
}

fn usage(
    provider: &str,
    key: impl FnOnce() -> Option<crate::providers::ResolvedCredential>,
    fetch: impl FnOnce(&str) -> Result<Value, String>,
    ledger: Option<Value>,
    credential_store: Option<&crate::providers::CredentialStore>,
) -> Value {
    let mut value = balance(provider, key, fetch, credential_store);
    value["checkedAt"] = json!(now_ms());
    // The local ledger travels with the provider balance: the panel keeps the account card and
    // reads the rolling windows from here while no provider quota source exists.
    if let Some(ledger) = ledger {
        value["ledger"] = ledger;
    }
    value
}

fn balance(
    provider: &str,
    key: impl FnOnce() -> Option<crate::providers::ResolvedCredential>,
    fetch: impl FnOnce(&str) -> Result<Value, String>,
    credential_store: Option<&crate::providers::CredentialStore>,
) -> Value {
    let fail = |error: &str| json!({"provider": provider, "available": false, "error": error});
    if provider != "openrouter" {
        return fail("Provider does not offer a balance endpoint");
    }
    let Some(credential) = key().filter(|credential| !credential.value.trim().is_empty()) else {
        return fail("No provider key available");
    };
    match fetch(&credential.value) {
        Ok(body) => {
            let numbers = body["data"]["total_credits"]
                .as_f64()
                .zip(body["data"]["total_usage"].as_f64());
            match numbers {
                Some((total, used)) if total.is_finite() && used.is_finite() => {
                    record_credential(credential_store, provider, &credential, true);
                    json!({"provider": provider, "available": true, "total": total, "used": used, "remaining": total - used})
                }
                _ => fail("Invalid credits response"),
            }
        }
        Err(error) => {
            let lower = error.to_ascii_lowercase();
            let auth_rejected = error.contains("HTTP 401")
                || error.contains("HTTP 403")
                || lower.contains("unauthorized")
                || lower.contains("authentication");
            if auth_rejected {
                record_credential(credential_store, provider, &credential, false);
                return fail(&crate::providers::auth_rejection_message(
                    provider,
                    credential.source,
                    Some(if error.contains("403") { 403 } else { 401 }),
                ));
            }
            fail(&error)
        }
    }
}

fn credits(key: &str) -> Result<Value, String> {
    credits_at(key, "https://openrouter.ai/api/v1/credits")
}

fn credits_at(key: &str, url: &str) -> Result<Value, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .max_redirects(0)
        .build()
        .into();
    let mut response = agent
        .get(url)
        .header("Authorization", &format!("Bearer {key}"))
        .call()
        .map_err(|error| match error {
            ureq::Error::StatusCode(code) => format!("Credits endpoint returned HTTP {code}"),
            _ => "Credits request failed".into(),
        })?;
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|_| "Invalid credits response".to_string())?;
    serde_json::from_str(&body).map_err(|_| "Invalid credits response".into())
}

