//! Cross-platform system metrics & `/proc` encapsulation.
//!
//! All `/proc/...` reads live behind `#[cfg(target_os = "linux")]`. macOS reads its native
//! sources (`sysctl`, `vm_stat`, `top`, `ps`) and never touches `/proc`. Windows reads Win32 APIs
//! through `platform::winapi` (`GetSystemTimes`, `GlobalMemoryStatusEx`, `GetComputerNameExW`,
//! `GetSystemInfo`, Toolhelp32 process enumeration) and leaves unavailable fields honestly absent.

use std::path::Path;

/// Returns `Some(Path::new("/proc"))` on Linux, or `None` on other platforms.
pub fn proc_root() -> Option<&'static Path> {
    #[cfg(target_os = "linux")]
    {
        Some(Path::new("/proc"))
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// Reads `/proc/stat` on Linux, or returns `None` on other platforms.
pub fn read_proc_stat() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/stat").ok()
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// Reads `/proc/meminfo` on Linux, or returns `None` on other platforms.
pub fn read_proc_meminfo() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/meminfo").ok()
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// CPU sample returned by the OS-aware reader. `usage` is the fraction since the previous
/// sample (`None` on the first sample, or when the OS did not expose a reading).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CpuMetrics {
    pub usage: Option<f64>,
    pub cores: u32,
}

/// Memory bytes reported by the OS. `free` is the available/reclaimable figure, so
/// `used + free == total` and no value is invented when the OS does not report one. The
/// optional breakdown (apps, wired/system, compressed) is only filled where the OS exposes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryMetrics {
    pub total: u64,
    pub used: u64,
    pub free: u64,
    pub app: Option<u64>,
    pub wired: Option<u64>,
    pub compressed: Option<u64>,
}

/// One process row from the native process list (macOS `ps`, Windows Toolhelp32/PSAPI). Linux
/// keeps the richer `/proc/<pid>` reader in `probes.rs` (PSS, fdinfo VRAM, tick deltas) but still
/// reaches `/proc` through [`proc_root`].
#[derive(Debug, Clone, PartialEq)]
pub struct SystemProcess {
    pub pid: u32,
    pub parent: u32,
    /// `%cpu` as `ps` reports it; `None` when the column is not a finite non-negative number or
    /// the OS does not provide a per-process reading.
    pub cpu: Option<f64>,
    /// Resident memory in KiB; `None` when the OS could not read it.
    pub rss_kb: Option<u64>,
    /// `comm`: executable path (may contain spaces).
    pub executable: String,
    /// `args`: command line (executable plus arguments); empty when it was not obtained.
    pub command: String,
}

fn bytes_to_gb(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0 * 1024.0)
}

/// Returns `(total_gb, available_gb)` system RAM.
pub fn system_memory_gb() -> (f64, f64) {
    memory_metrics()
        .map(|metrics| (bytes_to_gb(metrics.total), bytes_to_gb(metrics.free)))
        .unwrap_or((0.0, 0.0))
}

/// Parses Linux `/proc/meminfo` text into total/available/free bytes.
pub fn parse_meminfo_bytes(text: &str) -> Option<MemoryMetrics> {
    let mut total_kb = None;
    let mut avail_kb = None;
    let mut free_kb = None;
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let key = parts.next().unwrap_or("");
        let value = parts.next().and_then(|v| v.parse::<u64>().ok());
        match key {
            "MemTotal:" => total_kb = value,
            "MemAvailable:" => avail_kb = value,
            "MemFree:" => free_kb = value,
            _ => {}
        }
    }
    let total_kb = total_kb?;
    let free_kb = avail_kb.or(free_kb).unwrap_or(0).min(total_kb);
    let total = total_kb.saturating_mul(1024);
    let free = free_kb.saturating_mul(1024);
    Some(MemoryMetrics {
        total,
        used: total.saturating_sub(free),
        free,
        app: None,
        wired: None,
        compressed: None,
    })
}

/// Parses Linux `/proc/meminfo` text into `(total_gb, available_gb)`.
pub fn parse_meminfo_gb(text: &str) -> Option<(f64, f64)> {
    let metrics = parse_meminfo_bytes(text)?;
    Some((bytes_to_gb(metrics.total), bytes_to_gb(metrics.free)))
}

/// Native memory metrics for the running OS. Windows reads `GlobalMemoryStatusEx` and leaves the
/// macOS-only app/wired/compressed breakdown `None` instead of inventing one.
pub fn memory_metrics() -> Option<MemoryMetrics> {
    #[cfg(target_os = "linux")]
    {
        read_proc_meminfo().and_then(|text| parse_meminfo_bytes(&text))
    }
    #[cfg(target_os = "macos")]
    {
        let total = sysctl_u64("hw.memsize")?;
        let text = run_tool("/usr/bin/vm_stat", "vm_stat", &[])?;
        let stats = parse_vm_stat(&text)?;
        macos_memory_metrics(&stats, total, page_size_bytes())
    }
    #[cfg(target_os = "windows")]
    {
        let (total, available) = crate::platform::winapi::memory_status()?;
        windows_memory_metrics(total, available)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        None
    }
}

/// Windows memory metrics from `(total_phys, avail_phys)`. Pure so it is tested on any host.
/// `used = total - free`, `free` is clamped to `total`, and the breakdown stays `None`.
pub fn windows_memory_metrics(total: u64, available: u64) -> Option<MemoryMetrics> {
    if total == 0 {
        return None;
    }
    let free = available.min(total);
    Some(MemoryMetrics {
        total,
        used: total.saturating_sub(free),
        free,
        app: None,
        wired: None,
        compressed: None,
    })
}

/// Parses macOS `vm_stat` output. Pure parser so it can be tested on any host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VmStat {
    pub page_size: Option<u64>,
    pub free_pages: Option<u64>,
    pub speculative_pages: Option<u64>,
    pub inactive_pages: Option<u64>,
    pub active_pages: Option<u64>,
    pub wired_pages: Option<u64>,
    pub purgeable_pages: Option<u64>,
    pub compressor_pages: Option<u64>,
}

/// Computes macOS memory metrics from parsed `vm_stat` counters and total RAM. Pure so it can be
/// tested on any host. Available pages are free + speculative + inactive; purgeable is already
/// counted inside active/inactive and is never added again. Every value is clamped to `total`.
pub fn macos_memory_metrics(
    stats: &VmStat,
    total: u64,
    fallback_page_size: u64,
) -> Option<MemoryMetrics> {
    let free_pages = stats.free_pages?;
    let page_size = stats.page_size.unwrap_or(fallback_page_size);
    let available_pages = free_pages
        .saturating_add(stats.speculative_pages.unwrap_or(0))
        .saturating_add(stats.inactive_pages.unwrap_or(0));
    let free = available_pages.saturating_mul(page_size).min(total);
    let used = total.saturating_sub(free);
    let wired = stats
        .wired_pages
        .unwrap_or(0)
        .saturating_mul(page_size)
        .min(total);
    let compressed = stats
        .compressor_pages
        .unwrap_or(0)
        .saturating_mul(page_size)
        .min(total);
    let app = used.saturating_sub(wired.saturating_add(compressed));
    Some(MemoryMetrics {
        total,
        used,
        free,
        app: Some(app),
        wired: Some(wired),
        compressed: Some(compressed),
    })
}

fn parse_vm_counter(rest: &str) -> Option<u64> {
    rest.trim().trim_end_matches('.').trim().parse::<u64>().ok()
}

pub fn parse_vm_stat(text: &str) -> Option<VmStat> {
    let mut stats = VmStat::default();
    let mut saw_counter = false;
    for line in text.lines() {
        if stats.page_size.is_none() {
            if let Some(pos) = line.find("page size of ") {
                let rest = &line[pos + "page size of ".len()..];
                let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                if let Ok(size) = digits.parse::<u64>() {
                    if size > 0 {
                        stats.page_size = Some(size);
                    }
                }
            }
        }
        let trimmed = line.trim();
        let mut assign = |prefix: &str, slot: &mut Option<u64>| {
            if let Some(rest) = trimmed.strip_prefix(prefix) {
                if let Some(value) = parse_vm_counter(rest) {
                    *slot = Some(value);
                    saw_counter = true;
                }
            }
        };
        assign("Pages free:", &mut stats.free_pages);
        assign("Pages speculative:", &mut stats.speculative_pages);
        assign("Pages inactive:", &mut stats.inactive_pages);
        assign("Pages active:", &mut stats.active_pages);
        assign("Pages wired down:", &mut stats.wired_pages);
        assign("Pages purgeable:", &mut stats.purgeable_pages);
        assign(
            "Pages occupied by compressor:",
            &mut stats.compressor_pages,
        );
    }
    (saw_counter || stats.page_size.is_some()).then_some(stats)
}

/// Parses `/proc/stat`'s aggregate `cpu ` line and counts per-core `cpuN` lines.
/// Returns `(total_ticks, idle_ticks, cores)`.
pub fn parse_proc_stat_cpu(text: &str) -> Option<(u64, u64, u32)> {
    let line = text.lines().find(|line| line.starts_with("cpu "))?;
    let fields = line
        .split_whitespace()
        .skip(1)
        .take(8)
        .map(str::parse::<u64>)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    if fields.len() < 4 {
        return None;
    }
    // guest/guest_nice are already included in user/nice, so only sum the first eight.
    let total = fields.iter().sum::<u64>();
    let idle = fields[3] + fields.get(4).copied().unwrap_or(0);
    let cores = text
        .lines()
        .filter(|line| {
            line.strip_prefix("cpu")
                .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
        })
        .count() as u32;
    Some((total, idle, cores))
}

/// Computes usage from a cumulative CPU sample against the previous one and updates it.
pub fn sample_cpu_usage(
    total: u64,
    idle: u64,
    previous: &mut Option<(u64, u64)>,
) -> Option<f64> {
    let usage = previous.and_then(|old| {
        let total_delta = total.checked_sub(old.0)?;
        let idle_delta = idle.checked_sub(old.1)?;
        (total_delta > 0 && idle_delta <= total_delta)
            .then(|| 1.0 - idle_delta as f64 / total_delta as f64)
    });
    *previous = Some((total, idle));
    usage
}

/// Parses macOS `top -l 1 -n 0` output for the `CPU usage:` line.
pub fn parse_macos_cpu_usage(text: &str) -> Option<f64> {
    for line in text.lines() {
        let Some(pos) = line.find("CPU usage:") else {
            continue;
        };
        let rest = &line[pos + "CPU usage:".len()..];
        let mut user = None;
        let mut sys = None;
        let mut idle = None;
        for part in rest.split(',') {
            let part = part.trim();
            let Some(percent) = part.find('%') else {
                continue;
            };
            let number = part[..percent]
                .split_whitespace()
                .last()
                .and_then(|token| token.parse::<f64>().ok())
                .filter(|value| value.is_finite() && *value >= 0.0);
            let Some(value) = number else {
                continue;
            };
            let label = part[percent + 1..].trim().to_ascii_lowercase();
            if label.starts_with("user") {
                user = Some(value);
            } else if label.starts_with("sys") {
                sys = Some(value);
            } else if label.starts_with("idle") {
                idle = Some(value);
            }
        }
        if let Some(idle) = idle {
            return Some(((100.0 - idle) / 100.0).clamp(0.0, 1.0));
        }
        if let (Some(user), Some(sys)) = (user, sys) {
            return Some(((user + sys) / 100.0).clamp(0.0, 1.0));
        }
    }
    None
}

/// Parses a plain three-number load average (`/proc/loadavg` or `vm.loadavg` after brace trim).
pub fn parse_loadavg_text(text: &str) -> Option<Vec<f64>> {
    let values = text
        .split_whitespace()
        .take(3)
        .map(str::parse::<f64>)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    (values.len() == 3 && values.iter().all(|n| n.is_finite() && *n >= 0.0)).then_some(values)
}

/// Parses macOS `sysctl -n vm.loadavg` output (`{ 1.23 4.56 7.89 }`).
pub fn parse_macos_loadavg(text: &str) -> Option<Vec<f64>> {
    let cleaned = text
        .trim()
        .trim_start_matches('{')
        .trim_end_matches('}')
        .replace(',', " ");
    parse_loadavg_text(&cleaned)
}

/// Windows `GetSystemTimes` sample: `kernel` already includes `idle`, so
/// `total = kernel + user` and `usage = 1 - delta_idle / delta_total` between samples. The first
/// sample (or a zero delta) is `None`. Pure so it is tested on any host.
pub fn windows_cpu_sample(
    idle: u64,
    kernel: u64,
    user: u64,
    previous: &mut Option<(u64, u64)>,
) -> Option<f64> {
    let total = kernel.saturating_add(user);
    sample_cpu_usage(total, idle, previous)
}

/// CPU metrics for the running OS behind one function: Linux `/proc/stat`, macOS `top`+`sysctl`,
/// and Windows `GetSystemTimes`+`GetSystemInfo`.
pub fn cpu_metrics(previous: &mut Option<(u64, u64)>) -> Option<CpuMetrics> {
    #[cfg(target_os = "linux")]
    {
        let stat = read_proc_stat()?;
        let (total, idle, cores) = parse_proc_stat_cpu(&stat)?;
        let usage = sample_cpu_usage(total, idle, previous);
        Some(CpuMetrics { usage, cores })
    }
    #[cfg(target_os = "macos")]
    {
        let _ = previous;
        let cores = sysctl_u32("hw.ncpu")
            .or_else(|| {
                std::thread::available_parallelism()
                    .ok()
                    .map(|count| count.get() as u32)
            })
            .unwrap_or(0);
        let usage = run_tool("/usr/bin/top", "top", &["-l", "1", "-n", "0"])
            .and_then(|text| parse_macos_cpu_usage(&text));
        if cores == 0 && usage.is_none() {
            return None;
        }
        Some(CpuMetrics { usage, cores })
    }
    #[cfg(target_os = "windows")]
    {
        let (idle, kernel, user) = crate::platform::winapi::system_times()?;
        let usage = windows_cpu_sample(idle, kernel, user, previous);
        let cores = crate::platform::winapi::system_info()
            .map(|(processors, _)| processors)
            .filter(|processors| *processors > 0)
            .or_else(|| {
                std::thread::available_parallelism()
                    .ok()
                    .map(|count| count.get() as u32)
            })
            .unwrap_or(0);
        if cores == 0 && usage.is_none() {
            return None;
        }
        Some(CpuMetrics { usage, cores })
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = previous;
        None
    }
}

/// System load averages. Linux reads `/proc/loadavg`; macOS reads `sysctl vm.loadavg`; Windows
/// returns an empty list instead of fabricated zeros (there is no load-average API).
pub fn load_average() -> Vec<f64> {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/loadavg")
            .ok()
            .and_then(|text| parse_loadavg_text(&text))
            .unwrap_or_default()
    }
    #[cfg(target_os = "macos")]
    {
        sysctl_value("vm.loadavg")
            .and_then(|text| parse_macos_loadavg(&text))
            .unwrap_or_default()
    }
    #[cfg(target_os = "windows")]
    {
        Vec::new()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        Vec::new()
    }
}

/// Parses macOS `ps -axo pid=,ppid=,%cpu=,rss=,comm=,args=` output.
pub fn parse_ps_output(text: &str) -> Vec<SystemProcess> {
    text.lines().filter_map(parse_ps_line).collect()
}

fn parse_ps_line(line: &str) -> Option<SystemProcess> {
    let mut rest = line.trim();
    if rest.is_empty() {
        return None;
    }
    let mut tokens = [""; 4];
    for slot in &mut tokens {
        let end = rest.find(char::is_whitespace)?;
        let token = &rest[..end];
        if token.is_empty() {
            return None;
        }
        *slot = token;
        rest = rest[end..].trim_start();
    }
    let pid = tokens[0].parse::<u32>().ok()?;
    let parent = tokens[1].parse::<u32>().ok()?;
    let cpu = tokens[2]
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite() && *value >= 0.0);
    let rss_kb = Some(tokens[3].parse::<u64>().ok()?);
    if rest.is_empty() {
        return None;
    }
    let (executable, command) = split_comm_args(rest);
    if executable.is_empty() {
        return None;
    }
    Some(SystemProcess {
        pid,
        parent,
        cpu,
        rss_kb,
        executable,
        command,
    })
}

/// Splits the `comm args` columns. Both may contain spaces: macOS app bundles live under paths
/// with spaces, and `args` repeats the executable as `argv[0]`. Prefer the boundary where the
/// right side repeats the left executable; fall back to the first whitespace run.
pub(crate) fn split_comm_args(rest: &str) -> (String, String) {
    let trimmed = rest.trim();
    if trimmed.is_empty() {
        return (String::new(), String::new());
    }
    let mut boundaries = Vec::new();
    let mut in_whitespace = false;
    for (index, ch) in trimmed.char_indices() {
        if ch.is_whitespace() {
            if !in_whitespace {
                boundaries.push(index);
                in_whitespace = true;
            }
        } else {
            in_whitespace = false;
        }
    }
    for &index in &boundaries {
        let left = trimmed[..index].trim_end();
        let right = trimmed[index..].trim_start();
        if left.is_empty() || right.is_empty() {
            continue;
        }
        if let Some(tail) = right.strip_prefix(left) {
            if right == left || tail.starts_with(char::is_whitespace) {
                return (left.to_owned(), right.to_owned());
            }
        }
    }
    if let Some(&index) = boundaries.first() {
        let left = trimmed[..index].trim_end();
        let right = trimmed[index..].trim_start();
        if !left.is_empty() && !right.is_empty() {
            return (left.to_owned(), right.to_owned());
        }
    }
    (trimmed.to_owned(), trimmed.to_owned())
}

/// Native process list for macOS (`ps`) and Windows (Toolhelp32/PSAPI). Linux keeps its `/proc`
/// reader in `probes.rs`.
pub fn processes() -> Option<Vec<SystemProcess>> {
    #[cfg(target_os = "windows")]
    {
        let entries = crate::platform::winapi::processes()?;
        Some(
            entries
                .into_iter()
                .map(|entry| SystemProcess {
                    pid: entry.pid,
                    parent: entry.parent,
                    cpu: None,
                    rss_kb: entry.rss_kb,
                    executable: entry.executable,
                    command: String::new(),
                })
                .collect(),
        )
    }
    #[cfg(target_os = "macos")]
    {
        let text = run_tool(
            "/bin/ps",
            "ps",
            &["-axo", "pid=,ppid=,%cpu=,rss=,comm=,args="],
        )?;
        Some(parse_ps_output(&text))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        None
    }
}

/// Returns the system hostname. Linux reads `/proc/sys/kernel/hostname`; macOS asks
/// `sysctl kern.hostname` (then `scutil LocalHostName`); Windows uses
/// `GetComputerNameExW(ComputerNameDnsHostname)` then `COMPUTERNAME`/`HOSTNAME`; env vars are the
/// final fallback.
pub fn hostname() -> String {
    #[cfg(target_os = "linux")]
    {
        if let Ok(name) = std::fs::read_to_string("/proc/sys/kernel/hostname") {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(name) = sysctl_value("kern.hostname") {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        if let Some(name) = run_tool("/usr/sbin/scutil", "scutil", &["--get", "LocalHostName"]) {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(name) = crate::platform::winapi::computer_name() {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        for key in ["COMPUTERNAME", "HOSTNAME"] {
            if let Ok(name) = std::env::var(key) {
                let trimmed = name.trim();
                if !trimmed.is_empty() {
                    return trimmed.to_string();
                }
            }
        }
    }
    if let Ok(name) = std::env::var("HOSTNAME").or_else(|_| std::env::var("COMPUTERNAME")) {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    String::new()
}

/// Returns the OS memory page size in bytes. Apple Silicon reports 16 KiB via `hw.pagesize`;
/// Linux reads `AT_PAGESZ` from `/proc/self/auxv` (fallback 4 KiB); Windows reads
/// `GetSystemInfo().dwPageSize` (fallback 4 KiB if the API reports zero).
pub fn page_size_bytes() -> u64 {
    #[cfg(target_os = "macos")]
    {
        sysctl_u64("hw.pagesize")
            .filter(|size| *size > 0)
            .unwrap_or(4096)
    }
    #[cfg(target_os = "linux")]
    {
        parse_auxv_page_size().unwrap_or(4096)
    }
    #[cfg(target_os = "windows")]
    {
        crate::platform::winapi::system_info()
            .map(|(_, page_size)| u64::from(page_size))
            .filter(|size| *size > 0)
            .unwrap_or(4096)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        4096
    }
}

#[cfg(target_os = "linux")]
fn parse_auxv_page_size() -> Option<u64> {
    let bytes = std::fs::read("/proc/self/auxv").ok()?;
    let width = std::mem::size_of::<usize>();
    if width != 8 && width != 4 {
        return None;
    }
    let word = |slice: &[u8]| -> u64 {
        if width == 8 {
            let mut buf = [0u8; 8];
            buf.copy_from_slice(&slice[..8]);
            u64::from_ne_bytes(buf)
        } else {
            let mut buf = [0u8; 4];
            buf.copy_from_slice(&slice[..4]);
            u32::from_ne_bytes(buf) as u64
        }
    };
    let mut offset = 0;
    while offset + width * 2 <= bytes.len() {
        let kind = word(&bytes[offset..offset + width]);
        let value = word(&bytes[offset + width..offset + width * 2]);
        if kind == 0 {
            break;
        }
        // AT_PAGESZ
        if kind == 6 && value > 0 {
            return Some(value);
        }
        offset += width * 2;
    }
    None
}

#[cfg(target_os = "macos")]
fn run_tool(absolute: &str, name: &str, args: &[&str]) -> Option<String> {
    let program = if Path::new(absolute).is_file() {
        absolute
    } else {
        name
    };
    let output = std::process::Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

#[cfg(target_os = "macos")]
fn sysctl_value(key: &str) -> Option<String> {
    run_tool("/usr/sbin/sysctl", "sysctl", &["-n", key]).map(|text| text.trim().to_owned())
}

#[cfg(target_os = "macos")]
fn sysctl_u64(key: &str) -> Option<u64> {
    sysctl_value(key)?.parse::<u64>().ok()
}

#[cfg(target_os = "macos")]
fn sysctl_u32(key: &str) -> Option<u32> {
    sysctl_value(key)?.parse::<u32>().ok().filter(|value| *value > 0)
}

