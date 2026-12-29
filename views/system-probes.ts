import { host, signal } from "nsh";
import { panelState } from "./panels";

export interface SystemMemory {
  used?: number | null;
  total?: number | null;
  free?: number | null;
  app?: number | null;
  wired?: number | null;
  compressed?: number | null;
}

/** One GPU reading from the system probe: OS-aware fields plus optional live counters. */
export interface SystemGpu {
  name?: string | null;
  backend?: string | null;
  unified?: boolean | null;
  detail?: string | null;
  platform?: string | null;
  utilization?: number | null;
  memoryUsed?: number | null;
  memoryTotal?: number | null;
  memoryFree?: number | null;
  temperature?: number | null;
}

export interface GpuMemoryReading {
  total: number | null;
  used: number | null;
  free: number | null;
}

/** Honest VRAM fields: each one is filled only when the probe reports it, never zero or copied. */
export function gpuMemory(gpu: { memoryTotal?: unknown; memoryUsed?: unknown; memoryFree?: unknown } | null | undefined): GpuMemoryReading {
  return {
    total: isSystemNumber(gpu?.memoryTotal) && gpu.memoryTotal > 0 ? gpu.memoryTotal : null,
    used: isSystemNumber(gpu?.memoryUsed) && gpu.memoryUsed >= 0 ? gpu.memoryUsed : null,
    free: isSystemNumber(gpu?.memoryFree) && gpu.memoryFree >= 0 ? gpu.memoryFree : null,
  };
}

export interface SystemProbe {
  at: number;
  hostname?: string | null;
  platform?: string | null;
  cpu: { usage: number | null; cores?: number | null; load?: number[] | null } | null;
  memory?: SystemMemory | null;
  gpus: SystemGpu[];
  self?: { cpu?: number | null; memoryMb?: number | null; count?: number | null } | null;
  processes?: SystemProcess[] | null;
}

const gpuString = (value: unknown): string => typeof value === "string" ? value.trim() : "";
const isDisplayGpuName = (value: string): boolean => value.toLowerCase().includes("color lcd");

/** The GPU name as exposed by the OS, empty when it only names a display (e.g. Color LCD). */
export function gpuName(gpu: { name?: unknown } | null | undefined): string {
  const name = gpuString(gpu?.name);
  return name !== "" && !isDisplayGpuName(name) ? name : "";
}

export function gpuText(value: unknown): string {
  return gpuString(value);
}

/** Name, backend and detail of a GPU reading, deduplicated and without display-only names. */
export function gpuInfoParts(gpu: { name?: unknown; backend?: unknown; detail?: unknown } | null | undefined): string[] {
  const name = gpuName(gpu);
  const backend = gpuString(gpu?.backend);
  const detail = gpuString(gpu?.detail);
  const parts: string[] = [];
  const push = (value: string): void => {
    if (value === "" || isDisplayGpuName(value)) return;
    if (parts.some((part) => part.toLowerCase() === value.toLowerCase())) return;
    parts.push(value);
  };
  const nameInDetail = name !== "" && detail.toLowerCase().includes(name.toLowerCase());
  if (name !== "" && !nameInDetail) push(name);
  push(backend);
  push(detail);
  return parts;
}

export function gpuInfoText(gpu: { name?: unknown; backend?: unknown; detail?: unknown } | null | undefined): string {
  return gpuInfoParts(gpu).join(" · ");
}

export function isMacPlatform(...values: unknown[]): boolean {
  return values.some((value) => {
    const os = gpuString(value).toLowerCase();
    return os === "macos" || os === "darwin";
  });
}

export function isWindowsPlatform(...values: unknown[]): boolean {
  return values.some((value) => {
    const os = gpuString(value).toLowerCase();
    return os === "windows" || os === "win32";
  });
}

export interface SystemProcess { pid: number; kind: "app" | "llama" | "shell" | "comfy" | "other"; name: string; origin?: "app" | "service" | null; command?: string | null; cpu?: number | null; memoryMb?: number | null; gpuMb?: number | null }
export function isSystemNumber(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value);
}
export function systemFixed(value: number | null | undefined, digits = 1): string {
  return isSystemNumber(value) ? value.toFixed(digits) : "—";
}
export function systemValues(values: readonly (number | null | undefined)[]): number[] {
  return values.filter(isSystemNumber);
}
export const systemSeries = signal<Record<string, number[]>>({});
export const metricLimits = signal<Record<string, { warn: number; error: number }>>({});

export function recordSystem(data: SystemProbe): void {
  const memory = data.memory;
  const memoryPercent = memory && isSystemNumber(memory.total) && memory.total > 0 && isSystemNumber(memory.used)
    ? memory.used / memory.total * 100
    : null;
  const values: Record<string, number | null | undefined> = {
    "system-cpu": data.cpu?.usage == null ? null : data.cpu.usage * 100,
    "system-memory": memoryPercent,
    "system-self-cpu": data.self?.cpu,
    "system-self-memory": isSystemNumber(data.self?.memoryMb) && memoryPercent !== null ? data.self!.memoryMb! * 1048576 / memory!.total! * 100 : null,
  };
  (data.gpus ?? []).forEach((gpu, i) => {
    values[`system-gpu-${i}-utilization`] = isSystemNumber(gpu.utilization) ? gpu.utilization : null;
    const memory = gpuMemory(gpu);
    values[`system-gpu-${i}-memory`] = gpu.unified === true || memory.used === null || memory.total === null ? null : memory.used / memory.total * 100;
  });
  const next: Record<string, number[]> = {};
  for (const [key, value] of Object.entries(values)) {
    next[key] = isSystemNumber(value) ? systemValues([...(systemSeries()[key] ?? []), value]).slice(-30) : [];
  }
  systemSeries.set(next);
  systemProbe.set(data);
}

/** One rolling window of the local ledger (`UsageWindow` in the legacy types). */
export interface UsageLedgerWindow {
  key: "5h" | "week" | "month";
  since: number;
  costUsd: number;
  tokensIn: number;
  tokensOut: number;
  tasks: number;
}

/** One provider or project bucket of the month's spend (`SpendBucket` in the legacy types). */
export interface UsageLedgerBucket {
  key: string;
  label: string;
  costUsd: number;
  tasks: number;
  /** The cap for this provider, absent when it has none; project buckets carry none. */
  capUsd?: number;
}

/** One task of the month, as the ledger lists its cost (`SpendTask` in the legacy types). */
export interface UsageLedgerTask {
  id: string;
  request: string;
  project: string;
  provider: string;
  costUsd: number;
  createdAt: number;
}

/** The local spend ledger the shell sends with `ada.usage.probe` (`SpendSummary` in the legacy types). */
export interface UsageLedger {
  since: number;
  totalUsd: number;
  tasks: number;
  windows: UsageLedgerWindow[];
  monthlyCapUsd: number;
  taskCapUsd: number;
  warnPercent: number;
  byProvider: UsageLedgerBucket[];
  byProject: UsageLedgerBucket[];
  topTasks: UsageLedgerTask[];
}

export type UsageProbe = {
  provider: string;
  /** When the shell read the provider balance, in epoch milliseconds. */
  checkedAt?: number;
  /** The local ledger, absent when the shell has no database or the read failed. */
  ledger?: UsageLedger;
} & (
  | { available?: true; total: number; used: number; remaining: number }
  | { available: false; error: string }
);

/** One window a provider publishes (`QuotaWindow` in the legacy). */
export interface ProviderQuotaWindow {
  /** The provider's own label: `5h`, `weekly`, `monthly`... */
  window: string;
  /** 0..1 remaining, as the provider reports it. */
  remaining: number;
  resetAt?: string;
}

/** A provider's windows for one model family (`QuotaGroup` in the legacy). */
export interface ProviderQuotaGroup { name: string; windows: ProviderQuotaWindow[] }

/** The quota of one provider, or the reason it has none (`ProviderQuota` in the legacy). */
export interface ProviderQuota {
  provider: string;
  label: string;
  groups: ProviderQuotaGroup[];
  checkedAt: number;
  error?: string;
}

export const systemProbe = signal<SystemProbe | null>(null);
export const systemPaused = signal(false);
export const usageProbe = signal<UsageProbe | null>(null);
export const quotaProbe = signal<ProviderQuota[] | null>(null);

export function refreshSystem(): void {
  try { host.post("ada.system.probe", null); } catch { /* The shell is not connected. */ }
}

function tickSystem(): void {
  if (!systemPaused() && panelState().active === "system") refreshSystem();
}

export function refreshUsage(): void {
  try { host.post("ada.usage.probe", null); } catch { /* The shell is not connected. */ }
}

/** The provider quota table: each provider answers with its own CLI or key, or with its reason. */
export function refreshQuotas(): void {
  try { host.post("ada.quotas.probe", null); } catch { /* The shell is not connected. */ }
}

function tickUsage(): void {
  if (panelState().active === "usage") { refreshUsage(); refreshQuotas(); }
}

let systemStarted = false;
export function connectSystemProbes(): void {
  if (!systemStarted) {
    systemStarted = true;
    host.on<SystemProbe>("ada.system.probe", recordSystem);
    // NSH offers no unmount. A single interval persists and polls the active panel.
    setInterval(tickSystem, 2000);
  }
  setTimeout(() => { if (!systemPaused()) refreshSystem(); }, 0);
  setTimeout(() => { if (!systemPaused()) refreshSystem(); }, 500);
}

let usageStarted = false;
export function connectUsageProbes(): void {
  if (!usageStarted) {
    usageStarted = true;
    host.on<UsageProbe>("ada.usage.probe", (data) => usageProbe.set(data));
    host.on<ProviderQuota[]>("ada.quotas.probe", (data) => quotaProbe.set(data));
    setInterval(tickUsage, 2000);
  }
  setTimeout(refreshUsage, 0);
  setTimeout(refreshUsage, 500);
}

// Compatibility for consumers that still use the mount name.
export function mountSystemProbe(): void { connectSystemProbes(); }
export function mountUsageProbe(): void { connectUsageProbes(); }
