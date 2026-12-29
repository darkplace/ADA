//! Neutral, multi-adapter GPU and VRAM probing shared by the Assets GPU card and the System
//! panel. The OS-native source is always the primary enumeration; vendor tools are optional
//! field enrichment only and never a requirement or first path.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_json::{Value, json};

use super::{MAX_HOLDERS, PROBE_TIMEOUT, SMI_TIMEOUT, run_process};
use crate::platform::dirs::TargetOs;

/// One process holding the card, attributed by a real source (DRM fdinfo or an optional driver
/// query).
#[derive(Debug, Clone, PartialEq)]
pub struct Holder {
    pub name: String,
    pub used_mib: f64,
}

/// `readVram` (`gpu.ts:17-23`): the memory figures needed by local-model VRAM management.
#[derive(Debug, Clone, PartialEq)]
pub struct Vram {
    pub total_mib: f64,
    pub used_mib: f64,
    pub free_mib: f64,
    pub holders: Vec<Holder>,
}

/// One adapter's GPU card reading. Every memory field is independent and optional: it is filled
/// only when a source reports it (or two fields of the same source derive it).
#[derive(Debug, Clone, PartialEq)]
pub struct GpuReading {
    pub available: bool,
    pub total_mib: Option<f64>,
    pub used_mib: Option<f64>,
    pub free_mib: Option<f64>,
    pub holders: Vec<Holder>,
    pub platform: &'static str,
    pub name: Option<String>,
    pub backend: Option<String>,
    pub unified: Option<bool>,
    pub detail: Option<String>,
    pub error: Option<String>,
    /// Normalized PCI identity (`0000:0a:00.0`) when the OS exposes one; used to match optional
    /// tool rows before falling back to a unique name.
    pub pci_bus_id: Option<String>,
    /// Optional utilization percentage reported by an available enrichment tool.
    pub utilization: Option<f64>,
    /// Optional temperature (°C) reported by an available enrichment tool.
    pub temperature: Option<f64>,
}

/// Aggregate reading with one entry per real adapter exposed by the OS, never only the first.
#[derive(Debug, Clone, PartialEq)]
pub struct GpuReport {
    pub platform: &'static str,
    pub adapters: Vec<GpuReading>,
    pub error: Option<String>,
}

impl GpuReport {
    pub fn available(&self) -> bool {
        !self.adapters.is_empty()
    }

    /// Stable primary choice: first enumerated adapter that reports any memory field, else the
    /// first enumerated adapter. No vendor priority is applied.
    pub(super) fn primary(&self) -> Option<&GpuReading> {
        self.adapters
            .iter()
            .find(|reading| {
                reading.total_mib.is_some()
                    || reading.used_mib.is_some()
                    || reading.free_mib.is_some()
            })
            .or_else(|| self.adapters.first())
    }

    pub(super) fn to_json(&self, checked_at: i64) -> Value {
        let mut value = match self.primary() {
            Some(primary) => primary.to_json(checked_at),
            None => json!({
                "available": false,
                "error": self.error.as_deref().unwrap_or("No GPU adapter detected on this machine"),
                "platform": self.platform,
                "name": Value::Null,
                "backend": Value::Null,
                "unified": Value::Null,
                "detail": Value::Null,
                "checkedAt": checked_at,
            }),
        };
        if let Some(map) = value.as_object_mut() {
            map.insert(
                "adapters".into(),
                json!(self
                    .adapters
                    .iter()
                    .map(GpuReading::adapter_json)
                    .collect::<Vec<_>>()),
            );
        }
        value
    }
}

impl GpuReading {
    fn to_json(&self, checked_at: i64) -> Value {
        let mut map = self.fields_json();
        map.insert("checkedAt".into(), json!(checked_at));
        Value::Object(map)
    }

    fn adapter_json(&self) -> Value {
        Value::Object(self.fields_json())
    }

    fn fields_json(&self) -> serde_json::Map<String, Value> {
        let mut map = serde_json::Map::new();
        map.insert("available".into(), json!(self.available));
        if self.available {
            if let Some(total) = self.total_mib {
                map.insert("totalMiB".into(), json!(total));
            }
            if let Some(used) = self.used_mib {
                map.insert("usedMiB".into(), json!(used));
            }
            if let Some(free) = self.free_mib {
                map.insert("freeMiB".into(), json!(free));
            }
            map.insert(
                "holders".into(),
                json!(self
                    .holders
                    .iter()
                    .map(|holder| json!({
                        "name": holder.name,
                        "usedMiB": holder.used_mib,
                    }))
                    .collect::<Vec<_>>()),
            );
        } else if let Some(error) = &self.error {
            map.insert("error".into(), json!(error));
        }
        map.insert("platform".into(), json!(self.platform));
        map.insert("name".into(), json!(self.name));
        map.insert("backend".into(), json!(self.backend));
        map.insert("unified".into(), json!(self.unified));
        map.insert("utilization".into(), json!(self.utilization));
        map.insert("temperature".into(), json!(self.temperature));
        map.insert("detail".into(), json!(self.detail));
        map
    }
}

impl Vram {
    #[allow(dead_code)]
    fn to_json(&self, checked_at: i64) -> Value {
        json!({
            "available": true,
            "totalMiB": self.total_mib,
            "usedMiB": self.used_mib,
            "freeMiB": self.free_mib,
            "holders": self.holders.iter().map(|holder| json!({
                "name": holder.name,
                "usedMiB": holder.used_mib,
            })).collect::<Vec<_>>(),
            "checkedAt": checked_at,
        })
    }
}

/// `--query-gpu=memory.total,memory.used,memory.free --format=csv,noheader,nounits`
/// (`gpu.ts:31`): the first GPU's three figures, or `None` when the driver did not answer with
/// three finite numbers. Kept as a pure parser for optional driver enrichment output.
pub fn parse_memory(stdout: &str) -> Option<(f64, f64, f64)> {
    let first = stdout.lines().find(|line| !line.trim().is_empty())?;
    let fields: Vec<&str> = first.split(',').map(str::trim).collect();
    if fields.len() < 3 {
        return None;
    }
    let number = |field: &str| {
        field
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
    };
    Some((number(fields[0])?, number(fields[1])?, number(fields[2])?))
}

/// Parses a process-memory driver table (`--query-compute-apps=process_name,used_memory
/// --format=csv,noheader,nounits`, `gpu.ts:42`). The driver reports a process's whole command
/// line; the first word is the executable. Names are deduplicated keeping the first occurrence.
pub fn parse_holders(stdout: &str) -> Vec<Holder> {
    let mut seen = HashSet::new();
    let mut holders = Vec::new();
    for line in stdout.lines() {
        let mut fields = line.split(',');
        let name = fields
            .next()
            .unwrap_or_default()
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_owned();
        let used = fields
            .next()
            .unwrap_or_default()
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite());
        let Some(used_mib) = used else { continue };
        if name.is_empty() || !seen.insert(name.clone()) {
            continue;
        }
        holders.push(Holder { name, used_mib });
        if holders.len() >= MAX_HOLDERS {
            break;
        }
    }
    holders
}

/// Reads the card right now. `Err` carries the honest reason there is no reading with the current
/// usage figures (used for local-model VRAM management). Only the stable primary adapter is used.
pub fn read_vram() -> Result<Vram, String> {
    let report = system_gpu_report();
    let Some(reading) = report.primary() else {
        return Err(report
            .error
            .unwrap_or_else(|| "GPU memory is not available".to_owned()));
    };
    match (reading.total_mib, reading.used_mib, reading.free_mib) {
        (Some(total_mib), Some(used_mib), Some(free_mib)) => Ok(Vram {
            total_mib,
            used_mib,
            free_mib,
            holders: reading.holders.clone(),
        }),
        _ => Err("GPU memory usage is not available on this platform".into()),
    }
}

/// The probe seam: OS, program lookup, bounded command runner, text/file reader, directory
/// lister and optional native Windows enumerator are injectable so tests cover every OS without
/// touching the host.
pub struct GpuHost<'a> {
    pub(crate) os: TargetOs,
    pub(crate) which: &'a dyn Fn(&str) -> Option<PathBuf>,
    pub(crate) run: &'a dyn Fn(&str, &[&str]) -> Result<String, String>,
    pub(crate) read: &'a dyn Fn(&Path) -> Option<String>,
    pub(crate) list: &'a dyn Fn(&Path) -> Vec<String>,
    pub(crate) native_windows: &'a dyn Fn() -> Option<Vec<GpuSnapshot>>,
}

/// Native Windows adapter snapshot (DXGI) converted by the same honest-memory rules as the
/// synthetic fixtures.
#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)]
pub(crate) struct GpuSnapshot {
    pub name: String,
    pub backend: &'static str,
    pub detail: Option<String>,
    pub dedicated_bytes: Option<u64>,
    pub used_bytes: Option<u64>,
    pub luid: Option<u64>,
    pub vendor_id: Option<u32>,
    pub device_id: Option<u32>,
}

fn platform_name(os: TargetOs) -> &'static str {
    match os {
        TargetOs::MacOs => "macos",
        TargetOs::Linux => "linux",
        TargetOs::Windows => "windows",
        TargetOs::Other => "other",
    }
}

fn bytes_to_mib(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

/// Probes all GPUs for one OS. Linux enumerates `/sys/class/drm/card*/device`, macOS reads every
/// GPU entry from `system_profiler`, Windows uses native DXGI or CIM/WMI plus memory counters.
/// Vendor tools are optional enrichment after neutral enumeration.
pub fn probe_gpu_with(host: &GpuHost<'_>) -> GpuReport {
    let platform = platform_name(host.os);
    let (adapters, mut error) = match host.os {
        TargetOs::Linux => probe_linux(host, platform),
        TargetOs::MacOs => probe_macos(host, platform),
        TargetOs::Windows => probe_windows(host, platform),
        TargetOs::Other => (
            Vec::new(),
            Some("GPU detection is not supported on this platform".to_owned()),
        ),
    };
    if adapters.is_empty() {
        error = Some(error.unwrap_or_else(|| "No GPU adapter detected on this machine".to_owned()));
    } else {
        error = None;
    }
    GpuReport {
        platform,
        adapters,
        error,
    }
}

pub(crate) fn system_gpu_report() -> GpuReport {
    let which = |program: &str| {
        crate::platform::desktop::resolve_existing_opener(program).or_else(|| {
            let system = Path::new("/usr/sbin").join(program);
            system.is_file().then_some(system)
        })
    };
    let started = Instant::now();
    let run = |program: &str, args: &[&str]| {
        let resolved = which(program)
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| program.to_owned());
        let remaining = PROBE_TIMEOUT.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Err("GPU probe time budget is exhausted".to_owned());
        }
        run_process(&resolved, args, remaining.min(SMI_TIMEOUT))
    };
    let read = |path: &Path| -> Option<String> {
        if let Ok(text) = std::fs::read_to_string(path) {
            return Some(text);
        }
        std::fs::read_link(path)
            .ok()
            .and_then(|target| target.file_name().map(|name| name.to_string_lossy().into_owned()))
    };
    let list = |path: &Path| -> Vec<String> {
        std::fs::read_dir(path)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect()
    };
    let native_windows = || -> Option<Vec<GpuSnapshot>> {
        #[cfg(target_os = "windows")]
        {
            crate::platform::winapi::gpu_adapters()
        }
        #[cfg(not(target_os = "windows"))]
        {
            None
        }
    };
    let host = GpuHost {
        os: TargetOs::current(),
        which: &which,
        run: &run,
        read: &read,
        list: &list,
        native_windows: &native_windows,
    };
    probe_gpu_with(&host)
}

/// `gpuStatus` (`core.ts:599`) as the event's payload, adapted to the running OS.
pub fn gpu_status_json() -> Value {
    let checked_at = crate::usage::now_ms();
    system_gpu_report().to_json(checked_at)
}

// ---- Linux: DRM / sysfs -----------------------------------------------------------------------

const DRM_ROOT: &str = "/sys/class/drm";

fn read_text(host: &GpuHost<'_>, path: &Path) -> Option<String> {
    (host.read)(path)
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}

fn read_u64(host: &GpuHost<'_>, path: &Path) -> Option<u64> {
    read_text(host, path)?.parse::<u64>().ok()
}

fn driver_basename(text: &str) -> Option<String> {
    let trimmed = text.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let name = trimmed.rsplit('/').next().unwrap_or(trimmed).trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// Normalizes a PCI address from sysfs `PCI_SLOT_NAME` (`0000:0a:00.0`) or a tool's
/// `pci.bus_id` (`00000000:0A:00.0`) to the same canonical lowercase identity.
pub(super) fn normalize_pci_identity(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let (domain, rest) = trimmed.split_once(':')?;
    let (bus, rest) = rest.split_once(':')?;
    let (device, function) = rest.split_once('.')?;
    let number = |text: &str| -> Option<u32> {
        if text.is_empty() || text.len() > 8 || !text.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        u32::from_str_radix(text, 16).ok()
    };
    let domain = number(domain)?;
    let bus = number(bus)?;
    let device = number(device)?;
    let function = number(function)?;
    Some(format!("{domain:04x}:{bus:02x}:{device:02x}.{function:x}"))
}

fn parse_pci_slot(uevent: &str) -> Option<String> {
    for line in uevent.lines() {
        if let Some(slot) = line.strip_prefix("PCI_SLOT_NAME=") {
            if let Some(slot) = normalize_pci_identity(slot) {
                return Some(slot);
            }
        }
    }
    None
}

fn linux_fallback_name(
    vendor: Option<&str>,
    device: Option<&str>,
    driver: Option<&str>,
) -> Option<String> {
    match (vendor, device, driver) {
        (Some(vendor), Some(device), _) => Some(format!("GPU {vendor}:{device}")),
        (Some(vendor), None, _) => Some(format!("GPU {vendor}")),
        (None, Some(device), _) => Some(format!("GPU {device}")),
        (None, None, Some(driver)) => Some(format!("GPU {driver}")),
        (None, None, None) => None,
    }
}

fn linux_card_nodes(host: &GpuHost<'_>) -> Vec<String> {
    let mut cards: Vec<(u32, String)> = (host.list)(Path::new(DRM_ROOT))
        .into_iter()
        .filter_map(|name| {
            let suffix = name.strip_prefix("card")?;
            if suffix.is_empty() || !suffix.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            let index = suffix.parse::<u32>().ok()?;
            Some((index, name))
        })
        .collect();
    cards.sort_by_key(|(index, _)| *index);
    cards.dedup_by(|left, right| left.0 == right.0);
    cards.into_iter().map(|(_, name)| name).collect()
}

fn parse_linux_adapters(host: &GpuHost<'_>, platform: &'static str) -> Vec<GpuReading> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut adapters: Vec<GpuReading> = Vec::new();
    for card in linux_card_nodes(host) {
        let base = PathBuf::from(DRM_ROOT).join(&card).join("device");
        let vendor = read_text(host, &base.join("vendor"));
        let device = read_text(host, &base.join("device"));
        let driver = read_text(host, &base.join("driver")).and_then(|text| driver_basename(&text));
        if vendor.is_none() && device.is_none() && driver.is_none() {
            continue;
        }
        let uevent = read_text(host, &base.join("uevent"));
        let slot = uevent.as_deref().and_then(parse_pci_slot);
        // Real device identity only: PCI slot/address from uevent or the device link target.
        // Never collapse two adapters by vendor:device:driver alone.
        let dedup_key = slot.clone().or_else(|| read_text(host, &base));
        let product_name = read_text(host, &base.join("product_name"));
        let name = product_name
            .or_else(|| linux_fallback_name(vendor.as_deref(), device.as_deref(), driver.as_deref()));
        let total_bytes = read_u64(host, &base.join("mem_info_vram_total")).filter(|bytes| *bytes > 0);
        let used_bytes = read_u64(host, &base.join("mem_info_vram_used"));
        let total_mib = total_bytes.map(bytes_to_mib);
        let used_mib = used_bytes.map(bytes_to_mib);
        let free_mib = match (total_bytes, used_bytes) {
            (Some(total), Some(used)) if used <= total => Some(bytes_to_mib(total - used)),
            _ => None,
        };
        let backend = Some(driver.clone().unwrap_or_else(|| "drm".to_owned()));
        let mut detail = String::from("DRM/sysfs");
        if let Some(driver) = &driver {
            detail.push_str(" · driver ");
            detail.push_str(driver);
        }
        let reading = GpuReading {
            available: true,
            total_mib,
            used_mib,
            free_mib,
            holders: Vec::new(),
            platform,
            name,
            backend,
            unified: None,
            detail: Some(detail),
            error: None,
            pci_bus_id: slot.clone(),
            utilization: None,
            temperature: None,
        };
        if let Some(key) = dedup_key {
            if let Some(&index) = seen.get(&key) {
                let existing = &mut adapters[index];
                if existing.name.is_none() {
                    existing.name = reading.name;
                }
                if existing.total_mib.is_none() {
                    existing.total_mib = reading.total_mib;
                }
                if existing.used_mib.is_none() {
                    existing.used_mib = reading.used_mib;
                }
                if existing.free_mib.is_none() {
                    existing.free_mib = reading.free_mib;
                }
                if existing.pci_bus_id.is_none() {
                    existing.pci_bus_id = reading.pci_bus_id;
                }
                continue;
            }
            seen.insert(key, adapters.len());
        }
        adapters.push(reading);
    }
    adapters
}

fn probe_linux(host: &GpuHost<'_>, platform: &'static str) -> (Vec<GpuReading>, Option<String>) {
    let mut adapters = parse_linux_adapters(host, platform);
    enrich_with_tools(host, &mut adapters);
    let error = adapters
        .is_empty()
        .then(|| "No GPU adapter detected on this machine".to_owned());
    (adapters, error)
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct ToolRow {
    pub(super) name: String,
    pub(super) pci_bus_id: Option<String>,
    pub(super) total_mib: Option<f64>,
    pub(super) used_mib: Option<f64>,
    pub(super) free_mib: Option<f64>,
    pub(super) utilization: Option<f64>,
    pub(super) temperature: Option<f64>,
}

fn optional_f64(field: &str) -> Option<f64> {
    field
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite() && *value >= 0.0)
}

/// Parses an optional driver GPU table. The canonical query prints
/// `name,pci.bus_id,memory.total,memory.used,memory.free,utilization.gpu,temperature.gpu`.
/// Shorter legacy rows (`name,total,used,free` or `total,used,free`) are still understood.
/// Every field is independent; a missing or `N/A` cell stays `None`.
pub(super) fn parse_tool_gpu_rows(stdout: &str) -> Vec<ToolRow> {
    let mut rows = Vec::new();
    for line in stdout.lines().filter(|line| !line.trim().is_empty()) {
        let fields: Vec<&str> = line.split(',').map(str::trim).collect();
        let (name, pci_bus_id, values, utilization, temperature) = match fields.len() {
            7 => (
                fields[0].to_owned(),
                normalize_pci_identity(fields[1]),
                [
                    optional_f64(fields[2]),
                    optional_f64(fields[3]),
                    optional_f64(fields[4]),
                ],
                optional_f64(fields[5]),
                optional_f64(fields[6]),
            ),
            4 => (
                fields[0].to_owned(),
                None,
                [
                    optional_f64(fields[1]),
                    optional_f64(fields[2]),
                    optional_f64(fields[3]),
                ],
                None,
                None,
            ),
            3 => (
                String::new(),
                None,
                [
                    optional_f64(fields[0]),
                    optional_f64(fields[1]),
                    optional_f64(fields[2]),
                ],
                None,
                None,
            ),
            _ => continue,
        };
        let (total_mib, used_mib, mut free_mib) = (values[0], values[1], values[2]);
        if free_mib.is_none() {
            free_mib = total_mib
                .zip(used_mib)
                .filter(|(total, used)| used <= total)
                .map(|(total, used)| total - used);
        }
        if name.is_empty()
            && pci_bus_id.is_none()
            && total_mib.is_none()
            && used_mib.is_none()
            && free_mib.is_none()
            && utilization.is_none()
            && temperature.is_none()
        {
            continue;
        }
        rows.push(ToolRow {
            name,
            pci_bus_id,
            total_mib,
            used_mib,
            free_mib,
            utilization,
            temperature,
        });
    }
    rows
}

fn collect_rocm_fields(
    value: &Value,
    total: &mut Option<u64>,
    used: &mut Option<u64>,
    name: &mut Option<String>,
) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                let lower = key.to_ascii_lowercase();
                let text = child
                    .as_str()
                    .map(str::trim)
                    .or_else(|| child.as_u64().map(|_| ""))
                    .unwrap_or("");
                let is_used = lower.contains("vram used")
                    || lower.contains("used memory")
                    || lower.contains("used vram");
                if is_used {
                    if used.is_none() {
                        *used = child
                            .as_u64()
                            .or_else(|| text.parse::<u64>().ok());
                    }
                } else if (lower.contains("vram total") || lower.contains("total memory"))
                    && !lower.contains("used")
                {
                    if total.is_none() {
                        *total = child
                            .as_u64()
                            .or_else(|| text.parse::<u64>().ok());
                    }
                } else if lower.contains("card series") || lower.contains("card model") {
                    if name.is_none() {
                        *name = child
                            .as_str()
                            .map(str::trim)
                            .filter(|value| !value.is_empty())
                            .map(str::to_owned);
                    }
                }
                collect_rocm_fields(child, total, used, name);
            }
        }
        Value::Array(items) => items
            .iter()
            .for_each(|item| collect_rocm_fields(item, total, used, name)),
        _ => {}
    }
}

fn rocm_tool_row(total: Option<u64>, used: Option<u64>, name: Option<String>) -> Option<ToolRow> {
    let total_bytes = total.filter(|bytes| *bytes > 0);
    let total_mib = total_bytes.map(bytes_to_mib);
    let used_mib = used.map(bytes_to_mib);
    let free_mib = match (total_bytes, used) {
        (Some(total), Some(used)) if used <= total => Some(bytes_to_mib(total - used)),
        _ => None,
    };
    if name.is_some() || total_mib.is_some() || used_mib.is_some() {
        Some(ToolRow {
            name: name.unwrap_or_default(),
            pci_bus_id: None,
            total_mib,
            used_mib,
            free_mib,
            utilization: None,
            temperature: None,
        })
    } else {
        None
    }
}

pub(super) fn parse_rocm_rows(value: &Value) -> Vec<ToolRow> {
    let mut rows = Vec::new();
    if let Value::Object(map) = value {
        for (_, child) in map {
            if !child.is_object() {
                continue;
            }
            let mut total = None;
            let mut used = None;
            let mut name = None;
            collect_rocm_fields(child, &mut total, &mut used, &mut name);
            if let Some(row) = rocm_tool_row(total, used, name) {
                rows.push(row);
            }
        }
    }
    if rows.is_empty() {
        let mut total = None;
        let mut used = None;
        let mut name = None;
        collect_rocm_fields(value, &mut total, &mut used, &mut name);
        if let Some(row) = rocm_tool_row(total, used, name) {
            rows.push(row);
        }
    }
    rows
}

fn tool_name_matches(adapter: &GpuReading, tool_name: &str) -> bool {
    let tool_name = tool_name.trim().to_ascii_lowercase();
    if tool_name.is_empty() {
        return false;
    }
    adapter.name.as_deref().is_some_and(|name| {
        let name = name.trim().to_ascii_lowercase();
        !name.is_empty() && (name == tool_name || name.contains(&tool_name) || tool_name.contains(&name))
    })
}

fn row_identity_compatible(adapter: &GpuReading, row: &ToolRow) -> bool {
    match (&adapter.pci_bus_id, &row.pci_bus_id) {
        (Some(adapter_id), Some(row_id)) => adapter_id == row_id,
        _ => true,
    }
}

fn apply_tool_rows(adapters: &mut [GpuReading], rows: &[ToolRow]) {
    let mut used = vec![false; rows.len()];
    let mut matched: Vec<Option<usize>> = vec![None; adapters.len()];
    // Identity wins: a normalized PCI bus id matches exactly one adapter/row pair.
    for (index, adapter) in adapters.iter().enumerate() {
        let Some(identity) = adapter.pci_bus_id.as_deref() else {
            continue;
        };
        let candidates: Vec<usize> = rows
            .iter()
            .enumerate()
            .filter(|(row_index, row)| {
                !used[*row_index] && row.pci_bus_id.as_deref() == Some(identity)
            })
            .map(|(row_index, _)| row_index)
            .collect();
        if candidates.len() == 1 {
            used[candidates[0]] = true;
            matched[index] = Some(candidates[0]);
        }
    }
    // Name fallback only when it names one unused compatible row.
    for (index, adapter) in adapters.iter().enumerate() {
        if matched[index].is_some() {
            continue;
        }
        let candidates: Vec<usize> = rows
            .iter()
            .enumerate()
            .filter(|(row_index, row)| {
                !used[*row_index]
                    && row_identity_compatible(adapter, row)
                    && tool_name_matches(adapter, &row.name)
            })
            .map(|(row_index, _)| row_index)
            .collect();
        if candidates.len() == 1 {
            used[candidates[0]] = true;
            matched[index] = Some(candidates[0]);
        }
    }
    // An unnamed adapter may take the only remaining row, but never one of several.
    let unnamed_adapters = adapters.iter().filter(|other| other.name.is_none()).count();
    for (index, adapter) in adapters.iter().enumerate() {
        if matched[index].is_some() {
            continue;
        }
        let remaining: Vec<usize> = rows
            .iter()
            .enumerate()
            .filter(|(row_index, _)| !used[*row_index])
            .map(|(row_index, _)| row_index)
            .collect();
        if adapter.name.is_none() && unnamed_adapters == 1 && remaining.len() == 1 {
            used[remaining[0]] = true;
            matched[index] = Some(remaining[0]);
        }
    }
    for (adapter, row_index) in adapters.iter_mut().zip(matched) {
        let Some(row) = row_index.map(|index| &rows[index]) else {
            continue;
        };
        if !row.name.trim().is_empty() {
            adapter.name = Some(row.name.clone());
        }
        if adapter.total_mib.is_none() {
            adapter.total_mib = row.total_mib;
        }
        if adapter.used_mib.is_none() {
            adapter.used_mib = row.used_mib;
        }
        if adapter.free_mib.is_none() {
            adapter.free_mib = row.free_mib;
        }
        if adapter.utilization.is_none() {
            adapter.utilization = row.utilization;
        }
        if adapter.temperature.is_none() {
            adapter.temperature = row.temperature;
        }
    }
}

/// Optional, best-effort enrichment after neutral enumeration. One invocation per tool, only
/// tools that answer, and only matched adapters: tools never create adapters, never overwrite a
/// numeric field the OS source already reported (a non-empty tool name replaces a placeholder
/// name), and never attach another GPU's data.
fn enrich_with_tools(host: &GpuHost<'_>, adapters: &mut [GpuReading]) {
    if adapters.is_empty() {
        return;
    }
    if (host.which)("nvidia-smi").is_some() {
        if let Ok(output) = (host.run)(
            "nvidia-smi",
            &[
                "--query-gpu=name,pci.bus_id,memory.total,memory.used,memory.free,utilization.gpu,temperature.gpu",
                "--format=csv,noheader,nounits",
            ],
        ) {
            let rows = parse_tool_gpu_rows(&output);
            apply_tool_rows(adapters, &rows);
        }
    }
    if (host.which)("rocm-smi").is_some() {
        if let Ok(output) = (host.run)(
            "rocm-smi",
            &["--showproductname", "--showmeminfo", "vram", "--json"],
        ) {
            if let Ok(value) = serde_json::from_str::<Value>(&output) {
                let rows = parse_rocm_rows(&value);
                apply_tool_rows(adapters, &rows);
            }
        }
    }
}

// ---- macOS: system_profiler + sysctl ----------------------------------------------------------

fn parse_size_mib(text: &str) -> Option<f64> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("shared") {
        return None;
    }
    let mut number = String::new();
    let mut unit = String::new();
    for ch in trimmed.chars() {
        if ch.is_ascii_digit() || ch == '.' {
            if unit.is_empty() {
                number.push(ch);
            }
        } else if !ch.is_whitespace() {
            unit.push(ch);
        }
    }
    let value = number.parse::<f64>().ok()?;
    let unit = unit.to_ascii_lowercase();
    if unit.contains("gb") || unit == "g" {
        Some(value * 1024.0)
    } else if unit.is_empty() || unit.contains("mb") || unit == "m" {
        Some(value)
    } else if unit.contains("kb") {
        Some(value / 1024.0)
    } else {
        None
    }
}

fn json_string<'a>(entry: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| {
        entry
            .get(*key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
    })
}

fn json_size_mib(entry: &Value, keys: &[&str]) -> Option<f64> {
    for key in keys {
        match entry.get(*key) {
            Some(Value::String(text)) => {
                if let Some(size) = parse_size_mib(text) {
                    return Some(size);
                }
            }
            Some(Value::Number(number)) => {
                if let Some(value) = number.as_f64() {
                    // system_profiler numeric VRAM is in MB, unless explicitly in bytes.
                    return Some(value);
                }
            }
            _ => {}
        }
    }
    None
}

fn macos_metal_supported(entry: &Value) -> Option<bool> {
    for key in [
        "spdisplays_metal",
        "spdisplays_metal_supported",
        "spdisplays_mtlgpufamilysupport",
        "metal",
    ] {
        if let Some(value) = entry.get(key) {
            if let Some(flag) = value.as_bool() {
                return Some(flag);
            }
            if let Some(text) = value.as_str() {
                let lower = text.to_ascii_lowercase();
                if lower.contains("unsupported") || lower.contains("not supported") {
                    return Some(false);
                }
                if !lower.trim().is_empty() {
                    return Some(
                        lower.contains("supported")
                            || lower.contains("metal")
                            || lower.starts_with("spdisplays_metal"),
                    );
                }
            }
        }
    }
    None
}

fn json_u32(entry: &Value, key: &str) -> Option<u32> {
    match entry.get(key)? {
        Value::Number(number) => number
            .as_u64()
            .and_then(|value| u32::try_from(value).ok()),
        Value::String(text) => text.trim().parse::<u32>().ok(),
        _ => None,
    }
}

/// A display name from `spdisplays_ndrvs` (or a parent fallback) must never be reported as a
/// GPU name: `Color LCD` is the built-in panel, not the GPU.
fn is_display_only_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    lower == "lcd"
        || lower == "color lcd"
        || lower.ends_with(" lcd")
        || lower.ends_with(" display")
        || lower.contains("display")
}

fn normalize_metal_family(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("unsupported") || lower.contains("not supported") {
        return None;
    }
    let after_prefix = lower.strip_prefix("spdisplays_").unwrap_or(&lower);
    if let Some(rest) = after_prefix.strip_prefix("metal") {
        let cleaned =
            rest.trim_matches(|c: char| c == '_' || c == '-' || c == ' ' || c == ':');
        if cleaned.is_empty() {
            return Some("Metal".to_owned());
        }
        if cleaned.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            let digits: String = cleaned.chars().take_while(|c| c.is_ascii_digit()).collect();
            return Some(format!("Metal {digits}"));
        }
    }
    if let Some(pos) = lower.find("metal") {
        let after = lower[pos + "metal".len()..]
            .trim_matches(|c: char| c == '_' || c == '-' || c == ' ' || c == ':');
        let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            return Some(format!("Metal {digits}"));
        }
    }
    None
}

fn macos_gpu_score(entry: &Value) -> u32 {
    let mut score = 0u32;
    if json_string(entry, &["sppci_model"]).is_some() {
        score += 16;
    }
    if json_string(entry, &["sppci_device_type"])
        .is_some_and(|kind| kind.to_ascii_lowercase().contains("gpu"))
    {
        score += 16;
    }
    if json_string(entry, &["spdisplays_vendor", "spdisplays_vendor_id"]).is_some() {
        score += 4;
    }
    if json_string(
        entry,
        &["spdisplays_mtlgpufamilysupport", "spdisplays_metal", "spdisplays_metal_supported"],
    )
    .is_some()
    {
        score += 4;
    }
    if json_u32(entry, "sppci_cores").is_some() {
        score += 4;
    }
    if json_string(
        entry,
        &["spdisplays_vram_shared", "spdisplays_vram_mb", "spdisplays_vram"],
    )
    .is_some()
    {
        score += 2;
    }
    if json_string(entry, &["_name"]).is_some_and(|name| !is_display_only_name(name)) {
        score += 8;
    }
    score
}

fn format_vram_mib(mib: f64) -> String {
    if mib >= 1024.0 && (mib % 1024.0).abs() < 0.01 {
        format!("{} GB VRAM", (mib / 1024.0).round() as u64)
    } else {
        format!("{mib:.0} MB VRAM")
    }
}

fn has_nonempty_value(entry: &Value, key: &str) -> bool {
    match entry.get(key) {
        Some(Value::String(text)) => !text.trim().is_empty(),
        Some(Value::Number(_)) => true,
        Some(Value::Bool(flag)) => *flag,
        _ => false,
    }
}

fn macos_reading_from_entry(
    entry: &Value,
    memory_bytes: Option<u64>,
    platform: &'static str,
) -> Option<GpuReading> {
    if macos_gpu_score(entry) == 0 {
        return None;
    }
    let model = json_string(entry, &["sppci_model"]).map(str::to_owned);
    let parent_name = json_string(entry, &["_name"])
        .filter(|name| !is_display_only_name(name))
        .map(str::to_owned);
    let vendor = json_string(entry, &["spdisplays_vendor", "spdisplays_vendor_id"])
        .map(str::to_owned);
    let name = model.or(parent_name).or_else(|| vendor.clone());
    let cores = json_u32(entry, "sppci_cores").filter(|cores| *cores > 0);
    let metal_family = json_string(
        entry,
        &[
            "spdisplays_mtlgpufamilysupport",
            "spdisplays_mtlgpufamily_support",
            "spdisplays_metal_family",
        ],
    )
    .and_then(normalize_metal_family)
    .or_else(|| json_string(entry, &["spdisplays_metal"]).and_then(normalize_metal_family));
    let metal_supported = macos_metal_supported(entry);
    let metal_label = match (metal_family.clone(), metal_supported) {
        (Some(label), _) => Some(label),
        (None, Some(true)) => Some("Metal supported".to_owned()),
        (None, Some(false)) => Some("Metal unsupported".to_owned()),
        (None, None) => None,
    };
    let has_metal = metal_family.is_some() || metal_supported == Some(true);
    let backend = has_metal.then(|| "metal".to_owned());

    let vram_text = json_string(entry, &["spdisplays_vram", "spdisplays_vram_shared"]);
    let vram_mib = json_size_mib(
        entry,
        &[
            "spdisplays_vram_shared",
            "spdisplays_vram_mb",
            "spdisplays_vram",
        ],
    );
    let shared_vram = vram_text.is_some_and(|text| {
        let lower = text.to_ascii_lowercase();
        lower.contains("shared") || lower.contains("unified")
    }) || has_nonempty_value(entry, "spdisplays_vram_shared")
        || has_nonempty_value(entry, "spdisplays_vram_unified");
    let discrete_vram = !shared_vram
        && (vram_text.is_some_and(|text| parse_size_mib(text).is_some())
            || json_size_mib(entry, &["spdisplays_vram_mb"]).is_some());
    let name_lower = name.as_deref().unwrap_or("").to_ascii_lowercase();
    let vendor_lower = vendor.as_deref().unwrap_or("").to_ascii_lowercase();
    let apple_gpu = vendor_lower.contains("apple")
        || name_lower.starts_with("apple m")
        || name_lower.contains("apple gpu");
    let soc_indicator = apple_gpu
        && json_string(entry, &["sppci_bus"]).is_some_and(|bus| {
            let lower = bus.to_ascii_lowercase();
            lower.contains("builtin") || lower.contains("soc") || lower.contains("integrated")
        });
    let looks_unified = !discrete_vram && (shared_vram || soc_indicator);
    let unified = if looks_unified {
        Some(true)
    } else if vram_mib.is_some() {
        Some(false)
    } else {
        None
    };
    let total_mib = if looks_unified {
        memory_bytes
            .filter(|bytes| *bytes > 0)
            .map(bytes_to_mib)
            .or(vram_mib)
    } else {
        vram_mib
    };

    if name.is_none()
        && cores.is_none()
        && metal_label.is_none()
        && total_mib.is_none()
        && vendor.is_none()
    {
        return None;
    }

    let mut parts: Vec<String> = Vec::new();
    if let Some(name) = &name {
        parts.push(name.clone());
    }
    if let Some(cores) = cores {
        parts.push(if cores == 1 {
            "1 core".to_owned()
        } else {
            format!("{cores} cores")
        });
    }
    if looks_unified {
        parts.push("unified memory".to_owned());
    } else if let Some(mib) = total_mib {
        parts.push(format_vram_mib(mib));
    }
    if let Some(label) = &metal_label {
        parts.push(label.clone());
    }
    let detail = (!parts.is_empty()).then(|| parts.join(" · "));

    Some(GpuReading {
        available: true,
        total_mib,
        used_mib: None,
        free_mib: None,
        holders: Vec::new(),
        platform,
        name,
        backend,
        unified,
        detail,
        error: None,
        pci_bus_id: None,
        utilization: None,
        temperature: None,
    })
}

/// Reads ALL GPU parent entries of `SPDisplaysDataType` (array or object), one reading per
/// adapter, never a screen from `spdisplays_ndrvs`/`Color LCD`.
pub(super) fn parse_macos_gpu(
    value: &Value,
    memory_bytes: Option<u64>,
    platform: &'static str,
) -> Vec<GpuReading> {
    let Some(displays) = value.get("SPDisplaysDataType") else {
        return Vec::new();
    };
    let entries: Vec<&Value> = match displays {
        Value::Array(items) => items.iter().collect(),
        Value::Object(_) => vec![displays],
        _ => return Vec::new(),
    };
    entries
        .into_iter()
        .filter_map(|entry| macos_reading_from_entry(entry, memory_bytes, platform))
        .collect()
}

fn probe_macos(host: &GpuHost<'_>, platform: &'static str) -> (Vec<GpuReading>, Option<String>) {
    let Some(profiler) = (host.which)("system_profiler") else {
        return (
            Vec::new(),
            Some("No GPU adapter detected on this machine".to_owned()),
        );
    };
    let profiler = profiler.display().to_string();
    let output = match (host.run)(&profiler, &["SPDisplaysDataType", "-json"]) {
        Ok(output) => output,
        Err(_) => {
            return (
                Vec::new(),
                Some("GPU information could not be read from the operating system".to_owned()),
            )
        }
    };
    let value: Value = match serde_json::from_str(&output) {
        Ok(value) => value,
        Err(_) => {
            return (
                Vec::new(),
                Some("GPU information could not be read from the operating system".to_owned()),
            )
        }
    };
    let memory_bytes = (host.run)("sysctl", &["-n", "hw.memsize"])
        .ok()
        .and_then(|text| text.trim().parse::<u64>().ok())
        .filter(|bytes| *bytes > 0);
    let adapters = parse_macos_gpu(&value, memory_bytes, platform);
    let error = adapters
        .is_empty()
        .then(|| "No GPU adapter detected on this machine".to_owned());
    (adapters, error)
}

// ---- Windows: DXGI / CIM-WMI / GPU adapter memory counters -----------------------------------

const WINDOWS_GPU_SCRIPT: &str = r#"$ErrorActionPreference='SilentlyContinue';$adapters=@(Get-CimInstance Win32_VideoController | ForEach-Object {$luid=$null; if($_.PNPDeviceID){$p=Get-PnpDeviceProperty -InstanceId $_.PNPDeviceID -KeyName 'DEVPKEY_Device_Luid' -ErrorAction SilentlyContinue; if($p -and $p.Data){$d=$p.Data; if($d -is [byte[]] -and $d.Length -ge 8){$luid=('{0:x8}{1:x8}' -f [BitConverter]::ToInt32($d,4),[BitConverter]::ToUInt32($d,0))} elseif($d -is [uint64] -or $d -is [int64]){$luid=('{0:x16}' -f [uint64]$d)} else {$luid="$d"}}}; [pscustomobject]@{Name=$_.Name; AdapterRAM=$_.AdapterRAM; DriverVersion=$_.DriverVersion; Status=$_.Status; PnpDeviceId=$_.PNPDeviceID; Luid=$luid}});$memory=@(Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUAdapterMemory | ForEach-Object {[pscustomobject]@{Name=$_.Name; DedicatedUsage=$_.DedicatedUsage; DedicatedLimit=$_.DedicatedLimit}});[pscustomobject]@{adapters=[array]$adapters; memory=[array]$memory} | ConvertTo-Json -Depth 5 -Compress"#;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct PerfMemory {
    pub(super) total_bytes: Option<u64>,
    pub(super) used_bytes: Option<u64>,
    pub(super) free_bytes: Option<u64>,
}

fn optional_u64_value(raw: &Value) -> Option<u64> {
    match raw {
        Value::Number(number) => number
            .as_u64()
            .or_else(|| number.as_i64().filter(|value| *value >= 0).map(|value| value as u64)),
        Value::String(text) => {
            let trimmed = text.trim();
            if let Some(hex) = trimmed
                .strip_prefix("0x")
                .or_else(|| trimmed.strip_prefix("0X"))
            {
                u64::from_str_radix(hex, 16).ok()
            } else {
                trimmed.parse::<u64>().ok()
            }
        }
        _ => None,
    }
}

fn optional_u64_field(entry: &Value, keys: &[&str]) -> Option<u64> {
    keys.iter().find_map(|key| entry.get(*key).and_then(optional_u64_value))
}

pub(super) fn parse_luid_value(raw: &Value) -> Option<u64> {
    match raw {
        Value::Number(number) => number
            .as_u64()
            .or_else(|| number.as_i64().filter(|value| *value >= 0).map(|value| value as u64)),
        Value::String(text) => {
            let trimmed = text.trim();
            let lower = trimmed.to_ascii_lowercase();
            if let Some(hex) = lower.strip_prefix("0x") {
                return u64::from_str_radix(hex, 16).ok();
            }
            if !lower.is_empty()
                && lower.len() >= 8
                && lower.chars().all(|c| c.is_ascii_hexdigit())
            {
                return u64::from_str_radix(&lower, 16).ok();
            }
            trimmed.parse::<u64>().ok()
        }
        Value::Object(map) => {
            let low = map
                .get("LowPart")
                .or_else(|| map.get("lowPart"))
                .and_then(parse_luid_value)?;
            let high = map
                .get("HighPart")
                .or_else(|| map.get("highPart"))
                .and_then(optional_u64_value)
                .unwrap_or(0);
            Some(((high as u32 as u64) << 32) | (low as u32 as u64))
        }
        _ => None,
    }
}

/// Parses a GPU adapter memory counter instance name (`luid_0xHIGH_0xLOW_phys_0`) into the same
/// canonical 64-bit LUID value as the adapter enumeration.
pub(super) fn parse_perf_luid(name: &str) -> Option<u64> {
    let lower = name.to_ascii_lowercase();
    let index = lower.find("luid_")?;
    let rest = &lower[index + "luid_".len()..];
    let mut parts = rest.split('_');
    let high = parts.next()?;
    let low = parts.next()?;
    let high = high.strip_prefix("0x").unwrap_or(high);
    let low = low.strip_prefix("0x").unwrap_or(low);
    let high = u32::from_str_radix(high, 16).ok()?;
    let low = u32::from_str_radix(low, 16).ok()?;
    Some(((high as u64) << 32) | u64::from(low))
}

fn json_entries(value: Option<&Value>) -> Vec<&Value> {
    match value {
        Some(Value::Array(items)) => items.iter().collect(),
        Some(entry @ Value::Object(map)) if !map.is_empty() => vec![entry],
        _ => Vec::new(),
    }
}

pub(super) fn parse_windows_perf_memory(value: &Value) -> HashMap<u64, PerfMemory> {
    let mut memory = HashMap::new();
    for entry in json_entries(Some(value)) {
        let Some(name) = json_string(entry, &["Name", "name"]) else {
            continue;
        };
        let Some(luid) = parse_perf_luid(name) else {
            continue;
        };
        let total_bytes = optional_u64_field(entry, &["DedicatedLimit", "DedicatedLimitBytes"])
            .filter(|bytes| *bytes > 0);
        let used_bytes = optional_u64_field(entry, &["DedicatedUsage", "DedicatedUsageBytes"]);
        if total_bytes.is_none() && used_bytes.is_none() {
            continue;
        }
        let free_bytes = total_bytes
            .zip(used_bytes)
            .and_then(|(total, used)| (used <= total).then_some(total - used));
        memory.entry(luid).or_insert(PerfMemory {
            total_bytes,
            used_bytes,
            free_bytes,
        });
    }
    memory
}

/// `AdapterRAM` is a uint32 in `Win32_VideoController`: zero is invalid, `u32::MAX` is the
/// saturated value Windows reports for cards at/above 4 GiB, and anything above the uint32 range
/// is not a real reading. Only a plausible positive value becomes `memoryTotal`.
pub(super) fn parse_adapter_ram(raw: &Value) -> Option<u64> {
    let bytes = optional_u64_value(raw)?;
    (bytes > 0 && bytes < u64::from(u32::MAX)).then_some(bytes)
}

fn wmi_text(entry: &Value, key: &str) -> Option<String> {
    entry
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

#[derive(Debug, Clone, PartialEq)]
struct WindowsAdapter {
    luid: Option<u64>,
    driver: Option<String>,
    status: Option<String>,
    reading: GpuReading,
}

fn windows_adapter_from_entry(
    entry: &Value,
    memory: &HashMap<u64, PerfMemory>,
    platform: &'static str,
) -> Option<WindowsAdapter> {
    let name = json_string(entry, &["Name", "Description"]).map(str::to_owned)?;
    let direct_dxgi =
        entry.get("Description").is_some() || entry.get("DedicatedVideoMemory").is_some();
    let luid = entry
        .get("Luid")
        .or_else(|| entry.get("AdapterLuid"))
        .and_then(parse_luid_value);
    let mut total_mib;
    let mut used_mib;
    let mut free_mib;
    if direct_dxgi {
        let total_bytes = optional_u64_field(entry, &["DedicatedVideoMemory", "DedicatedMemoryBytes"])
            .filter(|bytes| *bytes > 0);
        let used_bytes = optional_u64_field(entry, &["CurrentUsage", "CurrentUsageBytes"]);
        total_mib = total_bytes.map(bytes_to_mib);
        used_mib = used_bytes.map(bytes_to_mib);
        free_mib = total_bytes
            .zip(used_bytes)
            .and_then(|(total, used)| (used <= total).then_some(bytes_to_mib(total - used)));
    } else {
        total_mib = entry.get("AdapterRAM").and_then(parse_adapter_ram).map(bytes_to_mib);
        used_mib = None;
        free_mib = None;
    }
    if let Some(perf) = luid.and_then(|value| memory.get(&value)) {
        if !direct_dxgi {
            if let Some(total) = perf.total_bytes {
                total_mib = Some(bytes_to_mib(total));
            }
        }
        if used_mib.is_none() {
            used_mib = perf.used_bytes.map(bytes_to_mib);
        }
        if free_mib.is_none() {
            free_mib = perf.free_bytes.map(bytes_to_mib);
        }
    }
    let unified = entry
        .get("Unified")
        .or_else(|| entry.get("unified"))
        .and_then(Value::as_bool);
    let backend = Some(if direct_dxgi {
        "dxgi".to_owned()
    } else {
        "wmi".to_owned()
    });
    let driver = wmi_text(entry, "DriverVersion");
    let status = wmi_text(entry, "Status");
    let mut detail = String::from(if direct_dxgi {
        "DXGI"
    } else {
        "Win32_VideoController"
    });
    if direct_dxgi {
        if let Some(vendor) = optional_u64_field(entry, &["VendorId", "vendorId"]) {
            detail.push_str(&format!(" · vendor {:#06x}", vendor as u32));
        }
        if let Some(device) = optional_u64_field(entry, &["DeviceId", "deviceId"]) {
            detail.push_str(&format!(" · device {:#06x}", device as u32));
        }
    }
    if let Some(driver) = &driver {
        detail.push_str(" · driver ");
        detail.push_str(driver);
    }
    if let Some(status) = &status {
        detail.push_str(" · status ");
        detail.push_str(status);
    }
    if !direct_dxgi && luid.is_some_and(|value| memory.contains_key(&value)) {
        detail.push_str(" · GPU adapter memory counters");
    }
    Some(WindowsAdapter {
        luid,
        driver,
        status,
        reading: GpuReading {
            available: true,
            total_mib,
            used_mib,
            free_mib,
            holders: Vec::new(),
            platform,
            name: Some(name),
            backend,
            unified,
            detail: Some(detail),
            error: None,
            pci_bus_id: None,
            utilization: None,
            temperature: None,
        },
    })
}

fn parse_windows_adapters(value: &Value, platform: &'static str) -> Vec<WindowsAdapter> {
    let (adapter_entries, memory) = match value {
        Value::Array(items) => (items.iter().collect(), HashMap::new()),
        Value::Object(map) if map.contains_key("adapters") => {
            let adapters = json_entries(map.get("adapters"));
            let memory = map
                .get("memory")
                .map(parse_windows_perf_memory)
                .unwrap_or_default();
            (adapters, memory)
        }
        Value::Object(_) => (vec![value], HashMap::new()),
        _ => return Vec::new(),
    };
    adapter_entries
        .into_iter()
        .filter_map(|entry| windows_adapter_from_entry(entry, &memory, platform))
        .collect()
}

/// Parses a combined Windows report: `{ adapters: [...], memory: [...] }` (CIM adapters plus
/// GPU Adapter Memory counter rows), a plain `Win32_VideoController` array/object, or a
/// DXGI-shaped adapter list. Every adapter entry becomes one reading; memory is matched by LUID.
#[allow(dead_code)]
pub(super) fn parse_windows_report(value: &Value, platform: &'static str) -> Vec<GpuReading> {
    parse_windows_adapters(value, platform)
        .into_iter()
        .map(|adapter| adapter.reading)
        .collect()
}

#[allow(dead_code)]
pub(super) fn parse_windows_wmi(value: &Value, platform: &'static str) -> Vec<GpuReading> {
    parse_windows_report(value, platform)
}

fn snapshot_reading(snapshot: &GpuSnapshot, platform: &'static str) -> GpuReading {
    let total_bytes = snapshot.dedicated_bytes.filter(|bytes| *bytes > 0);
    let total_mib = total_bytes.map(bytes_to_mib);
    let used_mib = snapshot.used_bytes.map(bytes_to_mib);
    let free_mib = match (total_bytes, snapshot.used_bytes) {
        (Some(total), Some(used)) if used <= total => Some(bytes_to_mib(total - used)),
        _ => None,
    };
    GpuReading {
        available: true,
        total_mib,
        used_mib,
        free_mib,
        holders: Vec::new(),
        platform,
        name: Some(snapshot.name.clone()),
        backend: Some(snapshot.backend.to_owned()),
        unified: None,
        detail: snapshot.detail.clone(),
        error: None,
        pci_bus_id: None,
        utilization: None,
        temperature: None,
    }
}

#[allow(dead_code)]
pub(super) fn windows_readings_from_native(
    snapshots: &[GpuSnapshot],
    platform: &'static str,
) -> Vec<GpuReading> {
    snapshots
        .iter()
        .map(|snapshot| snapshot_reading(snapshot, platform))
        .collect()
}

/// Merges DXGI snapshots with CIM/PDH entries matched by LUID, only filling fields DXGI did not
/// report. DXGI name, backend, total/used values are never overwritten.
fn merge_windows_sources(
    snapshots: &[GpuSnapshot],
    cim: &[WindowsAdapter],
    platform: &'static str,
) -> Vec<GpuReading> {
    snapshots
        .iter()
        .map(|snapshot| {
            let mut reading = snapshot_reading(snapshot, platform);
            let extra = snapshot
                .luid
                .and_then(|luid| cim.iter().find(|adapter| adapter.luid == Some(luid)));
            if let Some(extra) = extra {
                if reading.total_mib.is_none() {
                    reading.total_mib = extra.reading.total_mib;
                }
                if reading.used_mib.is_none() {
                    reading.used_mib = extra.reading.used_mib;
                }
                if reading.free_mib.is_none() {
                    reading.free_mib = extra.reading.free_mib;
                }
                if reading.unified.is_none() {
                    reading.unified = extra.reading.unified;
                }
                let detail = reading.detail.get_or_insert_with(|| "DXGI".to_owned());
                if let Some(driver) = &extra.driver {
                    if !detail.contains(driver) {
                        detail.push_str(" · driver ");
                        detail.push_str(driver);
                    }
                }
                if let Some(status) = &extra.status {
                    if !detail.contains(status) {
                        detail.push_str(" · status ");
                        detail.push_str(status);
                    }
                }
            }
            reading
        })
        .collect()
}

fn fetch_windows_cim(
    host: &GpuHost<'_>,
    platform: &'static str,
) -> Result<Vec<WindowsAdapter>, String> {
    if (host.which)("powershell").is_none() {
        return Ok(Vec::new());
    }
    let output = (host.run)(
        "powershell",
        &["-NoProfile", "-NonInteractive", "-Command", WINDOWS_GPU_SCRIPT],
    )
    .map_err(|_| "GPU information could not be read from the operating system".to_owned())?;
    let value: Value = serde_json::from_str(&output)
        .map_err(|_| "GPU information could not be read from the operating system".to_owned())?;
    Ok(parse_windows_adapters(&value, platform))
}

fn probe_windows(host: &GpuHost<'_>, platform: &'static str) -> (Vec<GpuReading>, Option<String>) {
    let native = (host.native_windows)();
    let cim = fetch_windows_cim(host, platform);
    let collect_cim = |cim: Result<Vec<WindowsAdapter>, String>| match cim {
        Ok(adapters) if !adapters.is_empty() => (
            adapters
                .into_iter()
                .map(|adapter| adapter.reading)
                .collect(),
            None,
        ),
        Ok(_) => (
            Vec::new(),
            Some("No GPU adapter detected on this machine".to_owned()),
        ),
        Err(reason) => (Vec::new(), Some(reason)),
    };
    let (mut adapters, error) = if let Some(snapshots) = native {
        if !snapshots.is_empty() {
            let entries = cim.unwrap_or_default();
            (
                merge_windows_sources(&snapshots, &entries, platform),
                None,
            )
        } else {
            collect_cim(cim)
        }
    } else {
        collect_cim(cim)
    };
    if !adapters.is_empty() {
        enrich_with_tools(host, &mut adapters);
    }
    (adapters, error)
}

/// First line of an error text, used by the bounded process runner.
pub(super) fn first_line(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default().trim();
    if line.is_empty() {
        "it printed nothing".to_owned()
    } else {
        line.chars().take(240).collect()
    }
}
