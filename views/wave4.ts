import { host, signal } from "nsh";
import {
  checkIntegration,
  providerModelsCapsMap,
  providerModelsContextsMap,
  providerModelsEffortsMap,
  providerModelsFreeMap,
  providerModelsMap,
  providerModelsMaxOutputsMap,
  settings,
  snapshot,
  t,
} from "./store";
import type {
  FreeHealthTarget,
  FreeHealthView,
  LocalModelInfo,
  LocalToolStatus,
  ModelCaps,
  PhaseProgress,
  PluginTraceEntry,
  RuntimeHealth,
  Snapshot,
  SpecialistAuthState,
  SpecialistQuotaNote,
  ToolingTool,
} from "./types";

let nextReq = 1;
const reqId = (prefix: string) => `w4-${prefix}-${nextReq++}`;
const asRec = (v: unknown): Record<string, unknown> | null =>
  v !== null && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : null;
const asStr = (v: unknown): string => (typeof v === "string" ? v : "");
const asNum = (v: unknown): number | undefined =>
  typeof v === "number" && Number.isFinite(v) ? v : undefined;

// ---------------------------------------------------------------------------
// 2.2 Local endpoint models, test action, toolStatus & provider models
// ---------------------------------------------------------------------------

export const localModelsList = signal<LocalModelInfo[]>([]);
export const localModelsBusy = signal(false);
export const localModelsError = signal<string | null>(null);
export const localToolStatus = signal<LocalToolStatus | null>(null);
export const localToolBusy = signal(false);
export const localActionBusy = signal("");
export const localActionStatus = signal("");
export const localActionError = signal<string | null>(null);

export { providerModelsMap };
export const providerModelsBusy = signal<Record<string, boolean>>({});
export const providerModelsError = signal<Record<string, string | null>>({});
const pendingProviderRequests = new Map<string, string>();
const pendingProviderTimers = new Map<string, ReturnType<typeof setTimeout>>();
const runtimeHealthTimers = new Map<string, ReturnType<typeof setTimeout>>();
/** How long a model list refresh waits for its event before ending with a readable state. */
const MODEL_REFRESH_TIMEOUT_MS = 15_000;

// FreeLLMAPI's decision models (`GET <base>/v1/decisions/models`), separate from the chat
// models in `snapshot.providers` and `/v1/models`; only `integrations.jev.models` fills this.
export const jevDecisionModels = signal<string[]>([]);
export const jevDecisionModelsBusy = signal(false);
export const jevDecisionModelsError = signal<string | null>(null);

// ---------------------------------------------------------------------------
// 2.3 Specialist auth, RuntimeHealth, FreeChain & Usage CSV export
// ---------------------------------------------------------------------------

export const runtimeHealthMap = signal<Record<string, RuntimeHealth>>({});
export const runtimeHealthBusy = signal<Record<string, boolean>>({});
export const runtimeHealthError = signal<string | null>(null);
export const specialistAuthMap = signal<Record<string, SpecialistAuthState>>({});
export const specialistAuthBusy = signal<Record<string, boolean>>({});

export const freeChainView = signal<FreeHealthView | null>(null);
export const freeChainBusy = signal("");
export const freeChainError = signal<string | null>(null);

export const usageExportBusy = signal(false);
export const usageExportResult = signal<{ ok?: boolean; path?: string; error?: string } | null>(null);

// ---------------------------------------------------------------------------
// 2.5 Tooling catalog install/verify and specialist CLI install
// ---------------------------------------------------------------------------

export const toolingTools = signal<ToolingTool[]>([]);
export const toolingStatusBusy = signal(false);
export const toolingStatusLoaded = signal(false);
export const toolingStatusError = signal<string | null>(null);
export const toolingActionBusy = signal<Record<string, boolean>>({});
export const toolingActionError = signal<Record<string, string | null>>({});
export const toolingActionDetail = signal<Record<string, string | null>>({});
export const toolingAdmin = signal<Record<string, { command: string; detail?: string }>>({});
export const toolingRecommendedBusy = signal(false);
/** Last `ada.tooling.progress` phase and detail of each tooling id while it installs. */
export const toolingProgress = signal<Record<string, PhaseProgress>>({});

export const specialistInstallBusy = signal<Record<string, boolean>>({});
export const specialistInstallError = signal<Record<string, string | null>>({});
export const specialistInstallInfo = signal<
  Record<string, { ok?: boolean; installed?: boolean; verified?: boolean; version?: string; path?: string; detail?: string }>
>({});
export const specialistAdmin = signal<Record<string, { command: string; detail?: string }>>({});
/** Last `ada.tooling.progress` phase and detail of each runtime while its CLI installs. */
export const specialistProgress = signal<Record<string, PhaseProgress>>({});

/** The localized label of `ada.tooling.progress`'s stable phase, or the literal phase if unknown. */
export function toolingPhaseLabel(phase: string): string {
  const raw = phase.trim();
  if (raw === "") return "";
  const key = `tooling.phase.${raw}`;
  const label = t(key);
  return label === key ? raw : label;
}

// ---------------------------------------------------------------------------
// 2.4 Plugin traces (plugins.trace / plugins.trace.list)
// ---------------------------------------------------------------------------

export const pluginTraceEntries = signal<PluginTraceEntry[]>([]);
export const pluginTraceLoading = signal(false);
export const pluginTraceError = signal<string | null>(null);

function postSafe(event: string, payload: unknown): boolean {
  try {
    host.post(event, payload);
    return true;
  } catch {
    return false;
  }
}

export function fetchLocalModels(): boolean {
  localModelsBusy.set(true);
  localModelsError.set(null);
  if (!postSafe("ada.local.models", { requestId: reqId("lm") })) {
    localModelsBusy.set(false);
    return false;
  }
  return true;
}

/** The local models known for this configuration, deduped: live probe, snapshot provider and settings. */
export function localModelIds(): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  const add = (raw: unknown): void => {
    if (typeof raw !== "string") return;
    const id = raw.trim();
    if (id === "" || seen.has(id)) return;
    seen.add(id);
    out.push(id);
  };
  for (const item of localModelsList()) add(item.id);
  const local = snapshot().providers.find((provider) => provider.id === "local");
  for (const model of local?.models ?? []) add(model);
  const doc = settings();
  add(doc.localModel);
  const extra = doc.localModels;
  if (Array.isArray(extra)) {
    for (const model of extra) add(model);
  } else if (typeof extra === "string") {
    add(extra);
  }
  return out;
}

let lastLocalModelsKey = "";

function localModelsConfigKey(): string {
  const doc = settings();
  const endpoint = typeof doc.localEndpoint === "string" ? doc.localEndpoint.trim() : "";
  const model = typeof doc.localModel === "string" ? doc.localModel.trim() : "";
  const rawExtra = doc.localModels;
  const extra = Array.isArray(rawExtra)
    ? rawExtra.filter((item): item is string => typeof item === "string").join(",")
    : typeof rawExtra === "string"
      ? rawExtra.trim()
      : "";
  const local = snapshot().providers.find((provider) => provider.id === "local");
  return [snapshot().revision, endpoint, model, extra, (local?.models ?? []).join(",")].join("|");
}

/**
 * Requests the local models when the local configuration or snapshot revision changed. `force`
 * refreshes on entering the catalog/Setup even if the key is unchanged; the key prevents loops.
 */
export function refreshLocalModelsIfStale(force = false): boolean {
  const key = localModelsConfigKey();
  if (!force && key === lastLocalModelsKey) return true;
  // A changed configuration always probes again: a slow old probe must not block the new endpoint.
  lastLocalModelsKey = key;
  if (!fetchLocalModels()) {
    lastLocalModelsKey = "";
    return false;
  }
  return true;
}

export function testLocalEndpoint(): void {
  localActionBusy.set("test");
  localActionError.set(null);
  localActionStatus.set("");
  if (!postSafe("ada.local.test", { requestId: reqId("lt") })) {
    localActionBusy.set("");
  }
}

export function fetchLocalToolStatus(): void {
  localToolBusy.set(true);
  if (!postSafe("ada.local.toolStatus", { requestId: reqId("lts") })) {
    localToolBusy.set(false);
  }
}

function clearTimer(map: Map<string, ReturnType<typeof setTimeout>>, key: string): void {
  const timer = map.get(key);
  if (timer !== undefined) {
    clearTimeout(timer);
    map.delete(key);
  }
}

export function fetchProviderModels(providerId: string, baseUrl?: string): void {
  if (!providerId || providerModelsBusy()[providerId] === true) return;
  const rid = reqId("pm");
  pendingProviderRequests.set(rid, providerId);
  providerModelsBusy.set({ ...providerModelsBusy(), [providerId]: true });
  providerModelsError.set({ ...providerModelsError(), [providerId]: null });
  if (!postSafe("ada.provider.models", { requestId: rid, providerId, provider: providerId, ...(baseUrl ? { baseUrl } : {}) })) {
    pendingProviderRequests.delete(rid);
    providerModelsBusy.set({ ...providerModelsBusy(), [providerId]: false });
    return;
  }
  clearTimer(pendingProviderTimers, rid);
  const timer = setTimeout(() => {
    pendingProviderTimers.delete(rid);
    if (pendingProviderRequests.get(rid) !== providerId) return;
    pendingProviderRequests.delete(rid);
    providerModelsBusy.set({ ...providerModelsBusy(), [providerId]: false });
    providerModelsError.set({ ...providerModelsError(), [providerId]: t("assets.engineDown") });
  }, MODEL_REFRESH_TIMEOUT_MS);
  pendingProviderTimers.set(rid, timer);
}

export function fetchJevDecisionModels(): void {
  if (jevDecisionModelsBusy()) return;
  jevDecisionModelsBusy.set(true);
  jevDecisionModelsError.set(null);
  if (!postSafe("integrations.jev.models", { provider: "freellmapi" })) {
    jevDecisionModelsBusy.set(false);
    jevDecisionModelsError.set(t("work.error"));
  }
}

function armRuntimeTimeout(key: string): void {
  clearTimer(runtimeHealthTimers, key);
  const timer = setTimeout(() => {
    runtimeHealthTimers.delete(key);
    if (runtimeHealthBusy()[key] !== true) return;
    runtimeHealthBusy.set({ ...runtimeHealthBusy(), [key]: false });
    runtimeHealthError.set(t("assets.engineDown"));
  }, MODEL_REFRESH_TIMEOUT_MS);
  runtimeHealthTimers.set(key, timer);
}

export function fetchRuntimeHealth(runtime?: string): void {
  const key = runtime ?? "all";
  runtimeHealthBusy.set({ ...runtimeHealthBusy(), [key]: true });
  runtimeHealthError.set(null);
  if (!postSafe("ada.runtime.health", { requestId: reqId("rh"), ...(runtime ? { runtime } : {}) })) {
    runtimeHealthBusy.set({ ...runtimeHealthBusy(), [key]: false });
    return;
  }
  armRuntimeTimeout(key);
}

export function refreshRuntimeHealth(runtime?: string): void {
  const key = runtime ?? "all";
  runtimeHealthBusy.set({ ...runtimeHealthBusy(), [key]: true });
  runtimeHealthError.set(null);
  if (!postSafe("ada.runtime.refresh", { requestId: reqId("rr"), ...(runtime ? { runtime } : {}) })) {
    runtimeHealthBusy.set({ ...runtimeHealthBusy(), [key]: false });
    return;
  }
  armRuntimeTimeout(key);
}

export function runSpecialistAuth(
  runtime: string,
  action: "login" | "logout" | "status" | "copyLogin",
  extra: { code?: string } = {},
): void {
  if (!runtime) return;
  specialistAuthBusy.set({ ...specialistAuthBusy(), [runtime]: true });
  if (!postSafe("ada.specialist.auth", { requestId: reqId("sa"), runtime, action, ...extra })) {
    specialistAuthBusy.set({ ...specialistAuthBusy(), [runtime]: false });
  }
}

type ToolingQueueAction = { id: string; action: "install" | "verify" };

let toolingQueue: ToolingQueueAction[] = [];
let toolingActive: ToolingQueueAction | null = null;
type PendingTooling = { id: string; action: "install" | "verify"; confirmed: boolean };
type PendingSpecialist = { runtime: string; confirmed: boolean };
const pendingTooling = new Map<string, PendingTooling>();
const pendingSpecialist = new Map<string, PendingSpecialist>();

function clearToolingPhase(id: string): void {
  const current = toolingProgress();
  if (current[id] === undefined) return;
  const next = { ...current };
  delete next[id];
  toolingProgress.set(next);
}

function clearSpecialistPhase(runtime: string): void {
  const current = specialistProgress();
  if (current[runtime] === undefined) return;
  const next = { ...current };
  delete next[runtime];
  specialistProgress.set(next);
}

function updateToolingRow(id: string, patch: Partial<ToolingTool>): void {
  const current = toolingTools();
  let changed = false;
  const next = current.map((tool) => {
    if (tool.id !== id) return tool;
    changed = true;
    return { ...tool, ...patch };
  });
  if (changed) toolingTools.set(next);
}

function failToolingAction(id: string, error: string): void {
  toolingActionBusy.set({ ...toolingActionBusy(), [id]: false });
  toolingActionError.set({ ...toolingActionError(), [id]: error });
  if (toolingActive?.id === id) advanceToolingQueue();
}

/** Re-probes engines/toolchains/agents in the shell after a tooling install/verify; old shells ignore it. */
export function refreshToolingDetection(): void {
  postSafe("ada.detection.refresh", {});
}

function recommendedCandidates(): ToolingQueueAction[] {
  const list: ToolingQueueAction[] = [];
  for (const tool of toolingTools()) {
    if (!tool.installable || (tool.installed && tool.verified)) continue;
    list.push({ id: tool.id, action: tool.installed ? "verify" : "install" });
  }
  return list;
}

export const hasRecommendedTooling = (): boolean => recommendedCandidates().length > 0;

function advanceToolingQueue(refreshIfEmpty = true): void {
  toolingActive = null;
  if (toolingQueue.length === 0) {
    if (toolingRecommendedBusy()) {
      toolingRecommendedBusy.set(false);
      if (refreshIfEmpty) fetchToolingStatus();
    }
    return;
  }
  const next = toolingQueue.shift()!;
  toolingActive = next;
  if (next.action === "install") installTooling(next.id);
  else verifyTooling(next.id);
}

export function fetchToolingStatus(): void {
  toolingStatusBusy.set(true);
  toolingStatusError.set(null);
  if (!postSafe("ada.tooling.status", { requestId: reqId("ts") })) {
    toolingStatusBusy.set(false);
    toolingStatusError.set(t("work.error"));
  }
}

export function installTooling(id: string, confirmAdmin?: boolean): void {
  if (!id) return;
  toolingActionBusy.set({ ...toolingActionBusy(), [id]: true });
  toolingActionError.set({ ...toolingActionError(), [id]: null });
  clearToolingPhase(id);
  if (confirmAdmin === true) {
    const admins = { ...toolingAdmin() };
    delete admins[id];
    toolingAdmin.set(admins);
  }
  const rid = reqId("ti");
  pendingTooling.set(rid, { id, action: "install", confirmed: confirmAdmin === true });
  if (
    !postSafe("ada.tooling.install", {
      requestId: rid,
      id,
      ...(confirmAdmin === true ? { confirmAdmin: true } : {}),
    })
  ) {
    pendingTooling.delete(rid);
    failToolingAction(id, t("work.error"));
  }
}

export function verifyTooling(id: string): void {
  if (!id) return;
  toolingActionBusy.set({ ...toolingActionBusy(), [id]: true });
  toolingActionError.set({ ...toolingActionError(), [id]: null });
  clearToolingPhase(id);
  const rid = reqId("tv");
  pendingTooling.set(rid, { id, action: "verify", confirmed: false });
  if (!postSafe("ada.tooling.verify", { requestId: rid, id })) {
    pendingTooling.delete(rid);
    failToolingAction(id, t("work.error"));
  }
}

export function confirmToolingAdmin(id: string): void {
  if (!toolingAdmin()[id]) return;
  installTooling(id, true);
}

export function cancelToolingAdmin(id: string): void {
  const admins = { ...toolingAdmin() };
  delete admins[id];
  toolingAdmin.set(admins);
}

export function installRecommendedTools(): void {
  if (toolingRecommendedBusy()) return;
  const queue = recommendedCandidates();
  if (queue.length === 0) {
    fetchToolingStatus();
    return;
  }
  toolingQueue = queue;
  toolingActive = null;
  toolingStatusError.set(null);
  for (const item of queue) {
    clearToolingPhase(item.id);
    toolingActionError.set({ ...toolingActionError(), [item.id]: null });
  }
  toolingRecommendedBusy.set(true);
  advanceToolingQueue();
}

export function installSpecialist(runtime: string, confirmAdmin?: boolean): void {
  if (!runtime || specialistInstallBusy()[runtime] === true) return;
  specialistInstallBusy.set({ ...specialistInstallBusy(), [runtime]: true });
  specialistInstallError.set({ ...specialistInstallError(), [runtime]: null });
  const infos = { ...specialistInstallInfo() };
  if (infos[runtime] !== undefined) {
    delete infos[runtime];
    specialistInstallInfo.set(infos);
  }
  clearSpecialistPhase(runtime);
  if (confirmAdmin === true) {
    const admins = { ...specialistAdmin() };
    delete admins[runtime];
    specialistAdmin.set(admins);
  }
  const rid = reqId("si");
  pendingSpecialist.set(rid, { runtime, confirmed: confirmAdmin === true });
  if (
    !postSafe("ada.specialist.install", {
      requestId: rid,
      runtime,
      ...(confirmAdmin === true ? { confirmAdmin: true } : {}),
    })
  ) {
    pendingSpecialist.delete(rid);
    specialistInstallBusy.set({ ...specialistInstallBusy(), [runtime]: false });
    specialistInstallError.set({ ...specialistInstallError(), [runtime]: t("work.error") });
  }
}

export function confirmSpecialistAdmin(runtime: string): void {
  if (!specialistAdmin()[runtime]) return;
  installSpecialist(runtime, true);
}

export function cancelSpecialistAdmin(runtime: string): void {
  const admins = { ...specialistAdmin() };
  delete admins[runtime];
  specialistAdmin.set(admins);
}

export function fetchFreeChainHealth(): void {
  freeChainBusy.set("all");
  freeChainError.set(null);
  if (!postSafe("ada.freechain.health", { requestId: reqId("fh") })) {
    freeChainBusy.set("");
  }
}

function resolveFreeTarget(
  target: string,
  provider?: string,
  model?: string,
): { provider: string; model: string } {
  const existing = (freeChainView()?.targets ?? []).find(
    (item) => item.id === target || `${item.provider}:${item.model ?? ""}` === target,
  );
  if (provider) {
    return { provider, model: model ?? existing?.model ?? "" };
  }
  if (existing) {
    return { provider: existing.provider, model: model ?? existing.model ?? "" };
  }
  if (target === "openrouter-free") {
    return { provider: "openrouter", model: model ?? "" };
  }
  if (target === "primary") {
    return {
      provider: asStr(settings().provider),
      model: asStr(settings().model),
    };
  }
  if (target === "local") {
    return {
      provider: "local",
      model: asStr(settings().localModel),
    };
  }
  const sep = target.indexOf(":");
  if (sep > 0) {
    return { provider: target.slice(0, sep), model: target.slice(sep + 1) };
  }
  return { provider: target, model: model ?? "" };
}

export function testFreeChainTarget(target: string, provider?: string, model?: string): void {
  if (!target && !provider) return;
  const resolved = resolveFreeTarget(target, provider, model);
  freeChainBusy.set(target || `${resolved.provider}:${resolved.model}`);
  freeChainError.set(null);
  if (!postSafe("ada.freechain.test", { requestId: reqId("ft"), provider: resolved.provider, model: resolved.model })) {
    freeChainBusy.set("");
  }
}

type UsageExportStage = "fetch" | "pick" | "write" | null;
let usageExportStage: UsageExportStage = null;
let pendingUsageCsv = "";

export function exportUsageCsv(): void {
  if (usageExportBusy()) return;
  usageExportBusy.set(true);
  usageExportResult.set(null);
  usageExportStage = "fetch";
  pendingUsageCsv = "";
  if (!postSafe("ada.usage.exportCsv", { requestId: reqId("ue") })) {
    usageExportStage = null;
    usageExportBusy.set(false);
    usageExportResult.set({ ok: false, error: t("work.error") });
  }
}

export function fetchPluginTraces(pluginId?: string): void {
  pluginTraceLoading.set(true);
  pluginTraceError.set(null);
  if (!postSafe("plugins.trace.list", { requestId: reqId("ptl"), ...(pluginId ? { pluginId } : {}) })) {
    pluginTraceLoading.set(false);
  }
}

export function clearPluginTraces(pluginId?: string): void {
  if (!pluginId) {
    pluginTraceEntries.set([]);
    return;
  }
  pluginTraceEntries.set(pluginTraceEntries().filter((entry) => entry.pluginId !== pluginId));
}

function parseExpiresAt(v: unknown): number | string | undefined {
  if (typeof v === "number" && Number.isFinite(v)) return v;
  if (typeof v === "string") {
    const trimmed = v.trim();
    if (!trimmed) return undefined;
    if (/^\d+$/.test(trimmed)) return Number(trimmed);
    const ms = Date.parse(trimmed);
    return Number.isFinite(ms) ? ms : trimmed;
  }
  return undefined;
}

function parseQuota(v: unknown): string | undefined {
  if (typeof v === "string") return v || undefined;
  const rec = asRec(v);
  if (!rec) return undefined;
  const detail = asStr(rec.detail);
  if (detail) return detail;
  const pct = asNum(rec.remainingPct);
  const reset = asStr(rec.resetAt);
  if (pct !== undefined) return reset ? `${pct}% (${reset})` : `${pct}%`;
  return reset || undefined;
}

function normalizeRuntimeHealthItem(raw: unknown, fallbackRuntime?: string): RuntimeHealth | null {
  const r = asRec(raw);
  if (!r) return null;
  const rt = asStr(r.runtime) || fallbackRuntime || "";
  if (!rt) return null;
  const cliInstalled =
    typeof r.cliInstalled === "boolean"
      ? r.cliInstalled
      : typeof r.installed === "boolean"
        ? r.installed
        : undefined;
  const installed = typeof r.installed === "boolean" ? r.installed : cliInstalled;
  const signedIn =
    typeof r.signedIn === "boolean"
      ? r.signedIn
      : typeof r.loggedIn === "boolean"
        ? r.loggedIn
        : undefined;
  const ready = typeof r.ready === "boolean" ? r.ready : installed === true;
  const verified = typeof r.verified === "boolean" ? r.verified : undefined;
  const detail = asStr(r.detail) || undefined;
  return {
    runtime: rt,
    label: asStr(r.label) || undefined,
    ready,
    installed,
    cliInstalled,
    verified,
    signedIn,
    version: asStr(r.version) || undefined,
    path: asStr(r.path) || undefined,
    account: asStr(r.account) || undefined,
    plan: asStr(r.plan) || undefined,
    expiresAt: parseExpiresAt(r.expiresAt),
    lastWriteAt: asNum(r.lastWriteAt),
    latencyMs: asNum(r.latencyMs),
    models: Array.isArray(r.models) ? r.models.filter((m): m is string => typeof m === "string") : [],
    quota: parseQuota(r.quota),
    quotas: Array.isArray(r.quotas)
      ? r.quotas
          .map((q): SpecialistQuotaNote | null => {
            const qr = asRec(q);
            return qr ? { model: asStr(qr.model) || undefined, reason: asStr(qr.reason) } : null;
          })
          .filter((q): q is SpecialistQuotaNote => q !== null)
      : undefined,
    detail,
    reason: asStr(r.reason) || (!ready ? detail : undefined) || undefined,
    error: asStr(r.error) || undefined,
    checkedAt: asNum(r.checkedAt) ?? Date.now(),
  };
}

export function normalizeRuntimeHealthList(raw: unknown): RuntimeHealth[] {
  if (Array.isArray(raw)) {
    return raw
      .map((item) => normalizeRuntimeHealthItem(item))
      .filter((x): x is RuntimeHealth => x !== null);
  }
  const rec = asRec(raw);
  if (!rec) return [];
  if (Array.isArray(rec.runtimes)) {
    return rec.runtimes
      .map((item) => normalizeRuntimeHealthItem(item))
      .filter((x): x is RuntimeHealth => x !== null);
  }
  const runtimesMap = asRec(rec.runtimes);
  if (runtimesMap) {
    return Object.entries(runtimesMap)
      .map(([rt, item]) => normalizeRuntimeHealthItem(item, rt))
      .filter((x): x is RuntimeHealth => x !== null);
  }
  if (typeof rec.runtime === "string") {
    const single = normalizeRuntimeHealthItem(rec);
    return single ? [single] : [];
  }
  return Object.entries(rec)
    .map(([rt, item]) => normalizeRuntimeHealthItem(item, rt))
    .filter((x): x is RuntimeHealth => x !== null);
}

export function syncRuntimeHealthFromSnapshot(): void {
  const list = normalizeRuntimeHealthList(snapshot().runtimeHealth);
  if (list.length === 0) return;
  const next = { ...runtimeHealthMap() };
  for (const item of list) {
    next[item.runtime] = item;
  }
  runtimeHealthMap.set(next);
}

function normalizeModel(raw: unknown): LocalModelInfo | null {
  if (typeof raw === "string") {
    const id = raw.trim();
    return id === "" ? null : { id, name: id };
  }
  const rec = asRec(raw);
  if (!rec) return null;
  const id = asStr(rec.id) || asStr(rec.model) || asStr(rec.name);
  if (id === "") return null;
  const name = asStr(rec.name) || id;
  return { id, name };
}

function normalizeTrace(raw: unknown): PluginTraceEntry | null {
  const rec = asRec(raw);
  if (!rec) return null;
  const pluginId = asStr(rec.pluginId);
  const event = asStr(rec.event) || asStr(rec.kind);
  if (!pluginId && !event) return null;
  return {
    taskId: asStr(rec.taskId) || undefined,
    pluginId: pluginId || "plugin",
    level: asStr(rec.level) || undefined,
    event: event || "event",
    message: asStr(rec.message) || undefined,
    data: asRec(rec.data) ?? undefined,
    ts: asNum(rec.ts) ?? asNum(rec.at) ?? Date.now(),
  };
}

function normalizeModelEfforts(raw: unknown): Record<string, string[]> {
  const rec = asRec(raw);
  if (!rec) return {};
  const out: Record<string, string[]> = {};
  for (const [rawModel, rawLevels] of Object.entries(rec)) {
    const model = rawModel.trim();
    if (model === "" || !Array.isArray(rawLevels)) continue;
    out[model] = rawLevels
      .filter((level): level is string => typeof level === "string" && level.trim() !== "")
      .map((level) => level.trim());
  }
  return out;
}

function normalizeModelFree(raw: unknown): Record<string, boolean> {
  const rec = asRec(raw);
  if (!rec) return {};
  const out: Record<string, boolean> = {};
  for (const [rawModel, flag] of Object.entries(rec)) {
    const model = rawModel.trim();
    if (model !== "" && typeof flag === "boolean") out[model] = flag;
  }
  return out;
}

function normalizeModelCaps(raw: unknown): Record<string, ModelCaps> {
  const rec = asRec(raw);
  if (!rec) return {};
  const out: Record<string, ModelCaps> = {};
  for (const [rawModel, value] of Object.entries(rec)) {
    const model = rawModel.trim();
    const caps = asRec(value);
    if (model === "" || !caps) continue;
    const entry: ModelCaps = {};
    if (typeof caps.tools === "boolean") entry.tools = caps.tools;
    if (typeof caps.reasoning === "boolean") entry.reasoning = caps.reasoning;
    if (typeof caps.vision === "boolean") entry.vision = caps.vision;
    if (Object.keys(entry).length > 0) out[model] = entry;
  }
  return out;
}

function normalizeModelContexts(raw: unknown): Record<string, number> {
  const rec = asRec(raw);
  if (!rec) return {};
  const out: Record<string, number> = {};
  for (const [rawModel, value] of Object.entries(rec)) {
    const model = rawModel.trim();
    if (model === "") continue;
    const tokens = typeof value === "number"
      ? value
      : (() => {
          const entry = asRec(value);
          return entry ? (asNum(entry.contextTokens) ?? asNum(entry.tokens) ?? null) : null;
        })();
    if (tokens !== null && tokens > 0) out[model] = tokens;
  }
  return out;
}

function normalizeModelMaxOutputs(raw: unknown): Record<string, number> {
  const rec = asRec(raw);
  if (!rec) return {};
  const out: Record<string, number> = {};
  for (const [rawModel, value] of Object.entries(rec)) {
    const model = rawModel.trim();
    if (model === "") continue;
    const tokens = typeof value === "number"
      ? value
      : (() => {
          const entry = asRec(value);
          return entry ? (asNum(entry.maxOutputTokens) ?? asNum(entry.tokens) ?? null) : null;
        })();
    if (tokens !== null && Number.isFinite(tokens) && tokens > 0) out[model] = tokens;
  }
  return out;
}

function normalizeToolingTool(raw: unknown): ToolingTool | null {
  const rec = asRec(raw);
  if (!rec) return null;
  const id = asStr(rec.id).trim();
  if (!id) return null;
  const prerequisites = Array.isArray(rec.prerequisites)
    ? rec.prerequisites
        .map((entry) => {
          const item = asRec(entry);
          if (!item) return null;
          const prereqId = asStr(item.id).trim();
          const name = asStr(item.name).trim() || prereqId;
          if (prereqId === "" && name === "") return null;
          return {
            id: prereqId || name,
            name,
            found: item.found === true,
            path: asStr(item.path) || undefined,
          };
        })
        .filter((item): item is NonNullable<typeof item> => item !== null)
    : [];
  return {
    id,
    title: asStr(rec.title) || id,
    purpose: asStr(rec.purpose) || "",
    group: asStr(rec.group) || "analysis",
    installed: rec.installed === true,
    verified: rec.verified === true,
    version: asStr(rec.version) || undefined,
    path: asStr(rec.path) || undefined,
    privilege: asStr(rec.privilege) === "admin" ? "admin" : "user",
    installable: rec.installable === true,
    detail: asStr(rec.detail) || undefined,
    prerequisites,
    latest: asStr(rec.latest).trim() || null,
  };
}

let connected = false;

export function connectWave4(): void {
  if (connected) return;
  connected = true;

  syncRuntimeHealthFromSnapshot();

  host.on<unknown>("ada.snapshot", () => {
    syncRuntimeHealthFromSnapshot();
  });
  // The shell emits `detection` after a platform re-probe; keep the snapshot view current even
  // when a fresh `ada.snapshot` has not landed yet.
  host.on<unknown>("detection", (raw) => {
    const rec = asRec(raw);
    if (!rec || !Array.isArray(rec.engines) || !Array.isArray(rec.toolchains) || !Array.isArray(rec.agents)) return;
    snapshot.set({ ...snapshot(), detection: raw as Snapshot["detection"] });
  });

  host.on<unknown>("ada.local.models", (raw) => {
    localModelsBusy.set(false);
    const rec = asRec(raw);
    const list = Array.isArray(raw) ? raw : rec?.models;
    const err = rec !== null && typeof rec.error === "string" && rec.error !== "" ? rec.error : null;
    localModelsError.set(err);
    if (Array.isArray(list)) {
      localModelsList.set(list.map(normalizeModel).filter((x): x is LocalModelInfo => x !== null));
    } else if (err !== null) {
      localModelsList.set([]);
    }
  });

  host.on<unknown>("ada.local.test", (raw) => {
    if (localActionBusy() === "test") localActionBusy.set("");
    const rec = asRec(raw);
    if (!rec) return;
    if (rec.ok === false || (typeof rec.error === "string" && rec.error)) {
      localActionError.set(asStr(rec.error) || t("work.error"));
      return;
    }
    if (Array.isArray(rec.models)) {
      const parsed = rec.models.map(normalizeModel).filter((x): x is LocalModelInfo => x !== null);
      if (parsed.length > 0) localModelsList.set(parsed);
    }
    const msg = asStr(rec.detail) || asStr(rec.message) || asStr(rec.status) || asStr(rec.state);
    localActionStatus.set(msg || t("common.ready"));
  });

  host.on<unknown>("ada.local.toolStatus", (raw) => {
    localToolBusy.set(false);
    const rec = asRec(raw);
    if (!rec) return;
    const toolsRec = asRec(rec.tools) ?? rec;
    const readEntry = (v: unknown) => {
      const r = asRec(v);
      if (!r) return undefined;
      return {
        found: r.found === true || r.installed === true,
        installed: r.installed === true || r.found === true,
        version: asStr(r.version) || undefined,
        path: asStr(r.path) || undefined,
      };
    };
    const commandsRec = asRec(rec.commands);
    const commands: Record<string, string> = {};
    if (commandsRec) {
      for (const [k, v] of Object.entries(commandsRec)) {
        if (typeof v === "string") commands[k] = v;
      }
    }
    localToolStatus.set({
      tools: {
        r2: readEntry(toolsRec.r2),
        r2pm: readEntry(toolsRec.r2pm),
        r2ai: readEntry(toolsRec.r2ai),
        decai: readEntry(toolsRec.decai),
      },
      commands,
    });
  });

  host.on<unknown>("ada.provider.models", (raw) => {
    const rec = asRec(raw);
    if (!rec) return;
    const rid = asStr(rec.requestId);
    const fromPending = rid ? pendingProviderRequests.get(rid) : undefined;
    if (rid) {
      clearTimer(pendingProviderTimers, rid);
      pendingProviderRequests.delete(rid);
    }
    const providerId = asStr(rec.providerId) || asStr(rec.provider) || fromPending || "";
    if (providerId) {
      for (const [key, pendingProvider] of [...pendingProviderRequests]) {
        if (pendingProvider === providerId) {
          clearTimer(pendingProviderTimers, key);
          pendingProviderRequests.delete(key);
        }
      }
    }
    if (providerId) {
      providerModelsBusy.set({ ...providerModelsBusy(), [providerId]: false });
    }
    if (typeof rec.error === "string" && rec.error) {
      if (providerId) {
        providerModelsError.set({ ...providerModelsError(), [providerId]: rec.error });
        providerModelsMap.set({ ...providerModelsMap(), [providerId]: [] });
        const detected = { ...providerModelsEffortsMap() };
        delete detected[providerId];
        providerModelsEffortsMap.set(detected);
        const free = { ...providerModelsFreeMap() };
        delete free[providerId];
        providerModelsFreeMap.set(free);
        const caps = { ...providerModelsCapsMap() };
        delete caps[providerId];
        providerModelsCapsMap.set(caps);
        const contexts = { ...providerModelsContextsMap() };
        delete contexts[providerId];
        providerModelsContextsMap.set(contexts);
        const maxOutputs = { ...providerModelsMaxOutputsMap() };
        delete maxOutputs[providerId];
        providerModelsMaxOutputsMap.set(maxOutputs);
      }
      return;
    }
    const models = Array.isArray(rec.models)
      ? rec.models.filter((m): m is string => typeof m === "string" && m.trim() !== "")
      : [];
    if (providerId) {
      providerModelsMap.set({ ...providerModelsMap(), [providerId]: models });
      providerModelsEffortsMap.set({ ...providerModelsEffortsMap(), [providerId]: normalizeModelEfforts(rec.efforts) });
      providerModelsFreeMap.set({ ...providerModelsFreeMap(), [providerId]: normalizeModelFree(rec.free) });
      providerModelsCapsMap.set({ ...providerModelsCapsMap(), [providerId]: normalizeModelCaps(rec.caps) });
      providerModelsContextsMap.set({
        ...providerModelsContextsMap(),
        [providerId]: normalizeModelContexts(rec.contexts ?? rec.modelContexts),
      });
      providerModelsMaxOutputsMap.set({
        ...providerModelsMaxOutputsMap(),
        [providerId]: normalizeModelMaxOutputs(rec.maxOutputs ?? rec.modelMaxOutputs),
      });
      providerModelsError.set({ ...providerModelsError(), [providerId]: null });
    }
  });

  host.on<unknown>("integrations.jev.models", (raw) => {
    jevDecisionModelsBusy.set(false);
    const rec = asRec(raw);
    if (!rec) return;
    const provider = asStr(rec.provider);
    if (provider !== "" && provider !== "freellmapi") return;
    const error = asStr(rec.error);
    if (error) {
      jevDecisionModelsError.set(error);
      jevDecisionModels.set([]);
      return;
    }
    const rawModels = Array.isArray(rec.models) ? rec.models : [];
    const seen = new Set<string>();
    const models: string[] = [];
    for (const entry of rawModels) {
      const item = asRec(entry);
      const id = (typeof entry === "string" ? entry : item ? asStr(item.id) || asStr(item.model) : "").trim();
      if (id === "" || id === "auto" || seen.has(id)) continue;
      seen.add(id);
      models.push(id);
      if (models.length >= 500) break;
    }
    jevDecisionModels.set(models);
    jevDecisionModelsError.set(null);
  });

  const handleRuntimeHealth = (raw: unknown) => {
    const rec = asRec(raw);
    const err = rec && typeof rec.error === "string" && rec.error ? rec.error : null;
    runtimeHealthError.set(err);
    const nextBusy = { ...runtimeHealthBusy() };
    nextBusy.all = false;
    clearTimer(runtimeHealthTimers, "all");
    const singleRuntime = rec ? asStr(rec.runtime) : "";
    if (singleRuntime) {
      nextBusy[singleRuntime] = false;
      clearTimer(runtimeHealthTimers, singleRuntime);
    }

    const list = normalizeRuntimeHealthList(raw);
    if (list.length > 0) {
      const next = { ...runtimeHealthMap() };
      for (const item of list) {
        next[item.runtime] = item;
        nextBusy[item.runtime] = false;
        clearTimer(runtimeHealthTimers, item.runtime);
      }
      runtimeHealthMap.set(next);
    }
    runtimeHealthBusy.set(nextBusy);
  };
  host.on<unknown>("ada.runtime.health", handleRuntimeHealth);
  host.on<unknown>("ada.runtime.refresh", handleRuntimeHealth);

  host.on<unknown>("ada.specialist.auth", (raw) => {
    const rec = asRec(raw);
    if (!rec) return;
    const runtime = asStr(rec.runtime);
    if (!runtime) return;
    specialistAuthBusy.set({ ...specialistAuthBusy(), [runtime]: false });
    const statusRec = asRec(rec.status) ?? rec;
    const signedIn =
      typeof statusRec.signedIn === "boolean"
        ? statusRec.signedIn
        : typeof statusRec.loggedIn === "boolean"
          ? statusRec.loggedIn
          : typeof rec.signedIn === "boolean"
            ? rec.signedIn
            : typeof rec.loggedIn === "boolean"
              ? rec.loggedIn
              : undefined;
    specialistAuthMap.set({
      ...specialistAuthMap(),
      [runtime]: {
        runtime,
        signedIn,
        loggedIn: signedIn,
        inProgress: typeof statusRec.inProgress === "boolean" ? statusRec.inProgress : undefined,
        account: asStr(statusRec.account) || asStr(rec.account) || undefined,
        plan: asStr(statusRec.plan) || asStr(rec.plan) || undefined,
        url: asStr(statusRec.url) || asStr(rec.url) || undefined,
        code: asStr(statusRec.code) || asStr(rec.code) || undefined,
        copied: statusRec.copied === true,
        detail: asStr(statusRec.detail) || asStr(rec.detail) || undefined,
        error: asStr(rec.error) || asStr(statusRec.error) || undefined,
      },
    });
    if (!rec.error && !statusRec.error && asStr(rec.action) !== "status" && asStr(rec.action) !== "copyLogin") {
      refreshRuntimeHealth(runtime);
    }
  });

  host.on<unknown>("ada.tooling.progress", (raw) => {
    const rec = asRec(raw);
    if (!rec) return;
    const rid = asStr(rec.requestId);
    const phase = asStr(rec.phase).trim();
    if (!phase) return;
    const detail = asStr(rec.detail);
    const runtimeRaw = asStr(rec.runtime).trim();
    const id = asStr(rec.id).trim();
    const pendingSpec = rid ? pendingSpecialist.get(rid) : undefined;
    const pendingTool = rid ? pendingTooling.get(rid) : undefined;
    if (pendingSpec !== undefined || runtimeRaw !== "") {
      const runtime = runtimeRaw || pendingSpec?.runtime || id;
      if (!runtime) return;
      specialistProgress.set({ ...specialistProgress(), [runtime]: { phase, detail } });
      return;
    }
    const toolId = pendingTool?.id || id;
    if (!toolId) return;
    toolingProgress.set({ ...toolingProgress(), [toolId]: { phase, detail } });
  });

  host.on<unknown>("ada.tooling.status", (raw) => {
    toolingStatusBusy.set(false);
    const rec = asRec(raw);
    if (!rec) return;
    const err = asStr(rec.error);
    if (err) {
      toolingStatusError.set(err);
      return;
    }
    const list = Array.isArray(rec.tools) ? rec.tools : [];
    toolingTools.set(list.map(normalizeToolingTool).filter((tool): tool is ToolingTool => tool !== null));
    toolingStatusLoaded.set(true);
    toolingStatusError.set(null);
  });

  host.on<unknown>("ada.tooling.install", (raw) => {
    const rec = asRec(raw);
    if (!rec) return;
    const rid = asStr(rec.requestId);
    const pending = rid ? pendingTooling.get(rid) : undefined;
    if (rid) pendingTooling.delete(rid);
    const id = asStr(rec.id) || pending?.id || "";
    if (!id) return;
    toolingActionBusy.set({ ...toolingActionBusy(), [id]: false });
    clearToolingPhase(id);
    const requiresAdmin = rec.requiresAdmin === true;
    const confirmed = pending?.confirmed === true;
    const command = asStr(rec.command);
    const detail = asStr(rec.detail) || undefined;
    const error = asStr(rec.error) || undefined;
    if (requiresAdmin) {
      toolingAdmin.set({ ...toolingAdmin(), [id]: { command, ...(detail ? { detail } : {}) } });
      if (confirmed) {
        toolingActionError.set({ ...toolingActionError(), [id]: error || detail || t("work.error") });
      } else {
        toolingActionError.set({ ...toolingActionError(), [id]: null });
      }
      if (detail) toolingActionDetail.set({ ...toolingActionDetail(), [id]: detail });
    } else {
      const admins = { ...toolingAdmin() };
      if (admins[id] !== undefined) {
        delete admins[id];
        toolingAdmin.set(admins);
      }
      const ok = rec.ok === true;
      const detailText = asStr(rec.detail);
      if (typeof rec.installed === "boolean" || typeof rec.verified === "boolean") {
        const patch: Partial<ToolingTool> = {};
        if (typeof rec.installed === "boolean") patch.installed = rec.installed;
        if (typeof rec.verified === "boolean") patch.verified = rec.verified;
        if (asStr(rec.version)) patch.version = asStr(rec.version);
        if (asStr(rec.path)) patch.path = asStr(rec.path);
        if (detailText) patch.detail = detailText;
        updateToolingRow(id, patch);
      } else if (ok) {
        updateToolingRow(id, {
          installed: true,
          verified: false,
          ...(asStr(rec.version) ? { version: asStr(rec.version) } : {}),
          ...(asStr(rec.path) ? { path: asStr(rec.path) } : {}),
          ...(detailText ? { detail: detailText } : {}),
        });
      } else if (detailText) {
        updateToolingRow(id, { detail: detailText });
      }
      if (ok) {
        toolingActionError.set({ ...toolingActionError(), [id]: null });
        if (detail) toolingActionDetail.set({ ...toolingActionDetail(), [id]: detail });
      } else {
        toolingActionError.set({ ...toolingActionError(), [id]: error || detail || t("work.error") });
        if (detail) toolingActionDetail.set({ ...toolingActionDetail(), [id]: detail });
      }
    }
    const succeeded = rec.ok === true || rec.installed === true || rec.verified === true;
    const queued = toolingActive !== null && toolingActive.id === id;
    if (queued) advanceToolingQueue(false);
    if (!requiresAdmin) {
      if (succeeded) refreshToolingDetection();
      if (id === "rea") checkIntegration("rea");
      fetchToolingStatus();
    } else if (queued && !toolingRecommendedBusy()) {
      fetchToolingStatus();
    }
  });

  host.on<unknown>("ada.tooling.verify", (raw) => {
    const rec = asRec(raw);
    if (!rec) return;
    const rid = asStr(rec.requestId);
    const pending = rid ? pendingTooling.get(rid) : undefined;
    if (rid) pendingTooling.delete(rid);
    const id = asStr(rec.id) || pending?.id || "";
    if (!id) return;
    toolingActionBusy.set({ ...toolingActionBusy(), [id]: false });
    clearToolingPhase(id);
    const ok = rec.ok === true;
    const detailText = asStr(rec.detail);
    const error = asStr(rec.error) || undefined;
    if (typeof rec.installed === "boolean" || typeof rec.verified === "boolean") {
      const patch: Partial<ToolingTool> = {};
      if (typeof rec.installed === "boolean") patch.installed = rec.installed;
      if (typeof rec.verified === "boolean") patch.verified = rec.verified;
      if (asStr(rec.version)) patch.version = asStr(rec.version);
      if (asStr(rec.path)) patch.path = asStr(rec.path);
      if (detailText) patch.detail = detailText;
      updateToolingRow(id, patch);
    } else if (ok) {
      updateToolingRow(id, {
        installed: true,
        verified: true,
        ...(asStr(rec.version) ? { version: asStr(rec.version) } : {}),
        ...(asStr(rec.path) ? { path: asStr(rec.path) } : {}),
        ...(detailText ? { detail: detailText } : {}),
      });
    } else if (detailText) {
      updateToolingRow(id, { detail: detailText });
    }
    if (ok) {
      toolingActionError.set({ ...toolingActionError(), [id]: null });
      if (detailText) toolingActionDetail.set({ ...toolingActionDetail(), [id]: detailText });
    } else {
      toolingActionError.set({ ...toolingActionError(), [id]: error || detailText || t("work.error") });
      if (detailText) toolingActionDetail.set({ ...toolingActionDetail(), [id]: detailText });
    }
    const queued = toolingActive !== null && toolingActive.id === id;
    if (queued) advanceToolingQueue(false);
    if (ok) refreshToolingDetection();
    if (id === "rea") checkIntegration("rea");
    fetchToolingStatus();
  });

  host.on<unknown>("ada.specialist.install", (raw) => {
    const rec = asRec(raw);
    if (!rec) return;
    const rid = asStr(rec.requestId);
    const pending = rid ? pendingSpecialist.get(rid) : undefined;
    if (rid) pendingSpecialist.delete(rid);
    const runtime = asStr(rec.runtime) || pending?.runtime || "";
    if (!runtime) return;
    specialistInstallBusy.set({ ...specialistInstallBusy(), [runtime]: false });
    clearSpecialistPhase(runtime);
    const requiresAdmin = rec.requiresAdmin === true;
    const confirmed = pending?.confirmed === true;
    const command = asStr(rec.command);
    const detail = asStr(rec.detail) || undefined;
    const error = asStr(rec.error) || undefined;
    if (requiresAdmin) {
      specialistAdmin.set({ ...specialistAdmin(), [runtime]: { command, ...(detail ? { detail } : {}) } });
      specialistInstallError.set({
        ...specialistInstallError(),
        [runtime]: confirmed ? error || detail || t("work.error") : null,
      });
      return;
    }
    const admins = { ...specialistAdmin() };
    if (admins[runtime] !== undefined) {
      delete admins[runtime];
      specialistAdmin.set(admins);
    }
    const ok = rec.ok === true;
    const installedRaw = typeof rec.installed === "boolean" ? rec.installed : undefined;
    const verifiedRaw = typeof rec.verified === "boolean" ? rec.verified : undefined;
    const installed = installedRaw ?? (ok ? true : undefined);
    const verified = verifiedRaw ?? (ok ? true : undefined);
    const version = asStr(rec.version) || undefined;
    const path = asStr(rec.path) || undefined;
    specialistInstallError.set({
      ...specialistInstallError(),
      [runtime]: ok ? null : error || detail || t("work.error"),
    });
    specialistInstallInfo.set({
      ...specialistInstallInfo(),
      [runtime]: {
        ok,
        ...(installed !== undefined ? { installed } : {}),
        ...(verified !== undefined ? { verified } : {}),
        ...(version ? { version } : {}),
        ...(path ? { path } : {}),
        ...(detail ? { detail } : {}),
      },
    });
    const prev = runtimeHealthMap()[runtime];
    if (prev || installed !== undefined || verified !== undefined || version || path || detail) {
      const base: RuntimeHealth = prev ?? { runtime, ready: false, models: [] };
      const nextInstalled = installed ?? base.installed ?? base.cliInstalled;
      const nextVerified = verified ?? base.verified;
      runtimeHealthMap.set({
        ...runtimeHealthMap(),
        [runtime]: {
          ...base,
          ...(installed !== undefined ? { installed, cliInstalled: installed } : {}),
          ...(verified !== undefined ? { verified } : {}),
          ...(version ? { version } : {}),
          ...(path ? { path } : {}),
          ...(detail ? { detail } : {}),
          ready: ok && nextInstalled === true && nextVerified !== false,
          ...(ok ? {} : { error: error || detail || t("work.error") }),
          checkedAt: Date.now(),
        },
      });
    }
    refreshRuntimeHealth(runtime);
  });

  const normalizeFreeTarget = (item: unknown): FreeHealthTarget | null => {
    const r = asRec(item);
    if (!r) return null;
    const provider = asStr(r.provider);
    const model = asStr(r.model) || undefined;
    const id = asStr(r.id) || (provider && model ? `${provider}:${model}` : provider);
    if (!id) return null;
    const ok = typeof r.ok === "boolean" ? r.ok : undefined;
    const status = asStr(r.status) || (ok !== undefined ? (ok ? "ok" : "failed") : "unknown");
    const error = asStr(r.error) || undefined;
    return {
      id,
      label: asStr(r.label) || id,
      provider: provider || id,
      baseUrl: asStr(r.baseUrl) || undefined,
      model,
      enabled: r.enabled !== false,
      ok,
      status,
      latencyMs: asNum(r.latencyMs),
      detail: asStr(r.detail) || error,
      error,
      cooldownUntil: asNum(r.cooldownUntil),
      checkedAt: asNum(r.checkedAt),
    };
  };

  const handleFreeHealth = (raw: unknown) => {
    freeChainBusy.set("");
    const rec = asRec(raw);
    if (!rec && !Array.isArray(raw)) return;
    if (rec && typeof rec.error === "string" && rec.error && !Array.isArray(rec.targets)) {
      freeChainError.set(rec.error);
      return;
    }
    const rawTargets = Array.isArray(rec?.targets) ? rec!.targets : Array.isArray(raw) ? raw : [];
    const targets: FreeHealthTarget[] = rawTargets
      .map(normalizeFreeTarget)
      .filter((x): x is FreeHealthTarget => x !== null);
    freeChainView.set({ targets });
  };

  const handleFreeTest = (raw: unknown) => {
    freeChainBusy.set("");
    const rec = asRec(raw);
    if (!rec) return;
    if (Array.isArray(rec.targets)) {
      handleFreeHealth(raw);
      return;
    }
    if (typeof rec.error === "string" && rec.error && !asStr(rec.id) && !asStr(rec.provider)) {
      freeChainError.set(rec.error);
      return;
    }
    const tested = normalizeFreeTarget(rec);
    if (!tested) return;
    const prev = freeChainView()?.targets ?? [];
    const idx = prev.findIndex(
      (item) =>
        item.id === tested.id ||
        (item.provider === tested.provider && (item.model ?? "") === (tested.model ?? "")),
    );
    if (idx >= 0) {
      const existing = prev[idx]!;
      const merged: FreeHealthTarget = {
        ...existing,
        ...tested,
        id: existing.id,
        label: existing.label && existing.label !== existing.id ? existing.label : tested.label,
      };
      const next = [...prev];
      next[idx] = merged;
      freeChainView.set({ targets: next });
    } else {
      freeChainView.set({ targets: [...prev, tested] });
    }
  };

  host.on<unknown>("ada.freechain.health", handleFreeHealth);
  host.on<unknown>("ada.freechain.test", handleFreeTest);

  host.on<unknown>("ada.usage.exportCsv", (raw) => {
    if (usageExportStage !== "fetch") return;
    const rec = asRec(raw);
    if (!rec) {
      usageExportStage = null;
      usageExportBusy.set(false);
      return;
    }
    if (rec.ok === false || (typeof rec.error === "string" && rec.error)) {
      usageExportStage = null;
      usageExportBusy.set(false);
      usageExportResult.set({
        ok: false,
        error: asStr(rec.error) || t("work.error"),
      });
      return;
    }
    const csv = typeof rec.csv === "string" ? rec.csv : "";
    if (!csv) {
      usageExportStage = null;
      usageExportBusy.set(false);
      usageExportResult.set({ ok: false, error: t("work.error") });
      return;
    }
    pendingUsageCsv = csv;
    usageExportStage = "pick";
    if (
      !postSafe("ada.fs.pickSave", {
        title: t("spend.export"),
        suggestedName: "ada-usage.csv",
        filters: ["csv"],
      })
    ) {
      usageExportStage = null;
      pendingUsageCsv = "";
      usageExportBusy.set(false);
      usageExportResult.set({ ok: false, error: t("work.error") });
    }
  });

  host.on<unknown>("ada.fs.picked", (raw) => {
    if (usageExportStage !== "pick") return;
    const rec = asRec(raw);
    if (!rec || rec.action !== "ada.fs.pickSave") return;
    if (typeof rec.error === "string" && rec.error) {
      usageExportStage = null;
      pendingUsageCsv = "";
      usageExportBusy.set(false);
      usageExportResult.set({ ok: false, error: rec.error });
      return;
    }
    if (rec.cancelled === true) {
      usageExportStage = null;
      pendingUsageCsv = "";
      usageExportBusy.set(false);
      usageExportResult.set(null);
      return;
    }
    const token = asStr(rec.token);
    if (!token) {
      usageExportStage = null;
      pendingUsageCsv = "";
      usageExportBusy.set(false);
      usageExportResult.set({ ok: false, error: t("work.error") });
      return;
    }
    usageExportStage = "write";
    const text = pendingUsageCsv;
    pendingUsageCsv = "";
    if (!postSafe("ada.fs.writeText", { token, text })) {
      usageExportStage = null;
      usageExportBusy.set(false);
      usageExportResult.set({ ok: false, error: t("work.error") });
    }
  });

  host.on<unknown>("ada.fs.written", (raw) => {
    if (usageExportStage !== "write") return;
    usageExportStage = null;
    usageExportBusy.set(false);
    const rec = asRec(raw);
    if (!rec || rec.ok === false) {
      usageExportResult.set({
        ok: false,
        error: (rec && asStr(rec.error)) || t("work.error"),
      });
      return;
    }
    usageExportResult.set({
      ok: true,
      path: asStr(rec.path) || undefined,
    });
  });

  host.on<unknown>("plugins.trace", (raw) => {
    const entry = normalizeTrace(raw);
    if (!entry) return;
    const prev = pluginTraceEntries();
    pluginTraceEntries.set([...prev.slice(-499), entry]);
  });

  host.on<unknown>("plugins.trace.list", (raw) => {
    pluginTraceLoading.set(false);
    const rec = asRec(raw);
    if (rec && typeof rec.error === "string" && rec.error) {
      pluginTraceError.set(rec.error);
      return;
    }
    const list = Array.isArray(raw) ? raw : rec?.entries;
    if (Array.isArray(list)) {
      pluginTraceEntries.set(list.map(normalizeTrace).filter((x): x is PluginTraceEntry => x !== null).slice(-500));
    }
  });
}
