import { host, signal } from "nsh";
import { refreshLibrary } from "./library";
import { t } from "./store";

/**
 * Sculta panel state over the phase 1 backend contract:
 *   views → app   sculta.status {} · sculta.start { jobId, projectId, code, name?, size?, view?, formats? } · sculta.cancel { jobId }
 *   app → views   sculta.status · sculta.queued { jobId } · sculta.progress { jobId, stage }
 *                 sculta.done { jobId, assets } · sculta.error { jobId, code, message } · sculta.cancelled { jobId }
 */

export const SCULTA_VIEWS = ["quad", "front", "back", "right", "left", "top", "iso"] as const;
export type ScultaView = (typeof SCULTA_VIEWS)[number];

export const SCULTA_FORMATS = ["glb", "png", "svg"] as const;
export type ScultaFormat = (typeof SCULTA_FORMATS)[number];

export const SCULTA_STAGES = ["evaluating", "exporting", "importing"] as const;
export type ScultaStage = (typeof SCULTA_STAGES)[number];

export const SCULTA_MIN_SIZE = 128;
export const SCULTA_MAX_SIZE = 2048;
export const SCULTA_DEFAULT_SIZE = 512;
export const SCULTA_MAX_CODE_CHARS = 64 * 1024;

export type ScultaPhase = "idle" | "queued" | "progress" | "done" | "error" | "cancelled";

export interface ScultaStatus {
  configured: boolean;
  available: boolean;
  binaryPath: string;
  expectedVersion: string;
  version?: string;
  platform: string;
  isolation: string;
  code?: string;
  message?: string;
}

export interface ScultaResultAsset {
  id: string;
  name: string;
  kind: string;
  mime: string;
  bytes: number;
  sha256: string;
}

export interface ScultaFailure {
  code: string;
  message: string;
}

export interface ScultaActionResult {
  kind: "install" | "verify";
  ok: boolean;
  code?: string;
  message?: string;
  asset?: string;
  sha256?: string;
  binaryPath?: string;
  version?: string;
  isolation?: string;
}

export const scultaStatus = signal<ScultaStatus | null>(null);
export const scultaStatusChecking = signal(false);
export const scultaInstallBusy = signal(false);
export const scultaVerifyBusy = signal(false);
export const scultaActionResult = signal<ScultaActionResult | null>(null);

const SCULTA_STATUS_TIMEOUT_MS = 15_000;
const SCULTA_INSTALL_TIMEOUT_MS = 300_000;
const SCULTA_VERIFY_TIMEOUT_MS = 20_000;

let statusTimer: ReturnType<typeof setTimeout> | null = null;
let installTimer: ReturnType<typeof setTimeout> | null = null;
let verifyTimer: ReturnType<typeof setTimeout> | null = null;

function stopTimer(timer: ReturnType<typeof setTimeout> | null): null {
  if (timer !== null) clearTimeout(timer);
  return null;
}

export const scultaCode = signal("");
export const scultaView = signal<ScultaView>("quad");
export const scultaSize = signal<number>(SCULTA_DEFAULT_SIZE);
export const scultaFormats = signal<ScultaFormat[]>(["glb", "png"]);

export const scultaJobId = signal<string | null>(null);
export const scultaPhase = signal<ScultaPhase>("idle");
export const scultaStage = signal<ScultaStage | null>(null);
export const scultaFailure = signal<ScultaFailure | null>(null);
export const scultaResults = signal<ScultaResultAsset[]>([]);

let sequence = 0;

const record = (value: unknown): Record<string, unknown> | null =>
  value !== null && typeof value === "object" && !Array.isArray(value) ? (value as Record<string, unknown>) : null;
const text = (value: unknown): string => (typeof value === "string" ? value : "");

function parseStatus(value: unknown): ScultaStatus | null {
  const data = record(value);
  if (data === null || typeof data.available !== "boolean") return null;
  const status: ScultaStatus = {
    configured: data.configured === true,
    available: data.available,
    binaryPath: text(data.binaryPath),
    expectedVersion: text(data.expectedVersion),
    platform: text(data.platform),
    isolation: text(data.isolation),
  };
  if (text(data.version) !== "") status.version = text(data.version);
  if (text(data.code) !== "") status.code = text(data.code);
  if (text(data.message) !== "") status.message = text(data.message);
  return status;
}

function parseAssets(value: unknown): ScultaResultAsset[] {
  if (!Array.isArray(value)) return [];
  const assets: ScultaResultAsset[] = [];
  for (const item of value) {
    const data = record(item);
    if (data === null) continue;
    const id = text(data.id);
    if (id === "") continue;
    assets.push({
      id,
      name: text(data.name),
      kind: text(data.kind),
      mime: text(data.mime),
      bytes: typeof data.bytes === "number" && Number.isFinite(data.bytes) ? data.bytes : 0,
      sha256: text(data.sha256),
    });
  }
  return assets;
}

function parseActionResult(kind: "install" | "verify", value: unknown): ScultaActionResult | null {
  const data = record(value);
  if (data === null || typeof data.ok !== "boolean") return null;
  const result: ScultaActionResult = { kind, ok: data.ok };
  const code = text(data.code);
  if (code !== "") result.code = code;
  const message = text(data.message);
  if (message !== "") result.message = message;
  const asset = text(data.asset);
  if (asset !== "") result.asset = asset;
  const sha256 = text(data.sha256);
  if (sha256 !== "") result.sha256 = sha256;
  const binaryPath = text(data.binaryPath);
  if (binaryPath !== "") result.binaryPath = binaryPath;
  const version = text(data.version);
  if (version !== "") result.version = version;
  const isolation = text(data.isolation);
  if (isolation !== "") result.isolation = isolation;
  return result;
}

function stageOf(value: unknown): ScultaStage | null {
  return typeof value === "string" && (SCULTA_STAGES as readonly string[]).includes(value) ? (value as ScultaStage) : null;
}

function mine(event: Record<string, unknown> | null): boolean {
  if (event === null) return false;
  const jobId = scultaJobId();
  const incoming = text(event.jobId);
  return jobId !== null && jobId !== "" && incoming === jobId;
}

export function scultaBusy(): boolean {
  const phase = scultaPhase();
  return phase === "queued" || phase === "progress";
}

export function canCancelSculta(): boolean {
  return scultaBusy() && scultaJobId() !== null;
}

export function canStartSculta(projectId: string | null): boolean {
  if (projectId === null || projectId.trim() === "") return false;
  const status = scultaStatus();
  if (status === null || !status.available) return false;
  if (scultaBusy()) return false;
  if (scultaCode().trim() === "") return false;
  if (scultaFormats().length === 0) return false;
  const size = scultaSize();
  return Number.isInteger(size) && size >= SCULTA_MIN_SIZE && size <= SCULTA_MAX_SIZE;
}

export function refreshScultaStatus(): void {
  scultaStatusChecking.set(true);
  statusTimer = stopTimer(statusTimer);
  try {
    host.post("sculta.status", {});
  } catch {
    scultaStatusChecking.set(false);
    scultaStatus.set({
      configured: false,
      available: false,
      binaryPath: "",
      expectedVersion: "",
      platform: "",
      isolation: "",
      code: "invalid-request",
      message: t("work.error"),
    });
    return;
  }
  statusTimer = setTimeout(() => {
    statusTimer = null;
    scultaStatusChecking.set(false);
  }, SCULTA_STATUS_TIMEOUT_MS);
}

/** Downloads and installs the pinned official Sculta release; only an explicit click calls this. */
export function installSculta(): void {
  if (scultaInstallBusy() || scultaVerifyBusy()) return;
  scultaActionResult.set(null);
  scultaInstallBusy.set(true);
  installTimer = stopTimer(installTimer);
  try {
    host.post("sculta.install", {});
  } catch {
    scultaInstallBusy.set(false);
    scultaActionResult.set({ kind: "install", ok: false, code: "invalid-request", message: t("work.error") });
    return;
  }
  installTimer = setTimeout(() => {
    installTimer = null;
    scultaInstallBusy.set(false);
    scultaActionResult.set({ kind: "install", ok: false, code: "timeout", message: t("sculta.installer.timeout") });
  }, SCULTA_INSTALL_TIMEOUT_MS);
}

/** Probes the resolved Sculta binary fresh, with its version handshake and isolation. */
export function verifySculta(): void {
  if (scultaInstallBusy() || scultaVerifyBusy()) return;
  scultaActionResult.set(null);
  scultaVerifyBusy.set(true);
  verifyTimer = stopTimer(verifyTimer);
  try {
    host.post("sculta.verify", {});
  } catch {
    scultaVerifyBusy.set(false);
    scultaActionResult.set({ kind: "verify", ok: false, code: "invalid-request", message: t("work.error") });
    return;
  }
  verifyTimer = setTimeout(() => {
    verifyTimer = null;
    scultaVerifyBusy.set(false);
    scultaActionResult.set({ kind: "verify", ok: false, code: "timeout", message: t("sculta.installer.timeout") });
  }, SCULTA_VERIFY_TIMEOUT_MS);
}

export function startSculta(projectId: string): void {
  if (!canStartSculta(projectId)) return;
  const jobId = `sculta-${Date.now().toString(36)}-${++sequence}`;
  scultaJobId.set(jobId);
  scultaPhase.set("queued");
  scultaStage.set(null);
  scultaFailure.set(null);
  scultaResults.set([]);
  try {
    host.post("sculta.start", {
      jobId,
      projectId,
      code: scultaCode(),
      size: scultaSize(),
      view: scultaView(),
      formats: [...scultaFormats()],
    });
  } catch {
    scultaPhase.set("error");
    scultaFailure.set({ code: "invalid-request", message: t("work.error") });
  }
}

export function cancelSculta(): void {
  const jobId = scultaJobId();
  if (jobId === null || !scultaBusy()) return;
  try {
    host.post("sculta.cancel", { jobId });
  } catch {
    scultaPhase.set("error");
    scultaFailure.set({ code: "invalid-request", message: t("work.error") });
  }
}

export function setScultaView(view: ScultaView): void {
  if ((SCULTA_VIEWS as readonly string[]).includes(view)) scultaView.set(view);
}

export function setScultaSize(value: number | null): void {
  if (value === null || !Number.isFinite(value)) return;
  scultaSize.set(Math.min(SCULTA_MAX_SIZE, Math.max(SCULTA_MIN_SIZE, Math.round(value))));
}

export function toggleScultaFormat(format: ScultaFormat): void {
  const current = scultaFormats();
  const next = current.includes(format) ? (current.length <= 1 ? current : current.filter((item) => item !== format)) : [...current, format];
  scultaFormats.set(SCULTA_FORMATS.filter((item) => next.includes(item)));
}

let connected = false;

/** Wires the Sculta events once, from the root and again on the panel mount (idempotent). */
export function connectSculta(): void {
  if (connected) return;
  connected = true;

  host.on<unknown>("sculta.status", (event) => {
    const status = parseStatus(event);
    if (status === null) return;
    statusTimer = stopTimer(statusTimer);
    scultaStatus.set(status);
    scultaStatusChecking.set(false);
  });

  host.on<unknown>("sculta.install", (event) => {
    const result = parseActionResult("install", event);
    if (result === null) return;
    installTimer = stopTimer(installTimer);
    scultaInstallBusy.set(false);
    scultaActionResult.set(result);
    refreshScultaStatus();
  });

  host.on<unknown>("sculta.verify", (event) => {
    const result = parseActionResult("verify", event);
    if (result === null) return;
    verifyTimer = stopTimer(verifyTimer);
    scultaVerifyBusy.set(false);
    scultaActionResult.set(result);
    refreshScultaStatus();
  });

  host.on<unknown>("sculta.queued", (event) => {
    const data = record(event);
    if (!mine(data)) return;
    scultaPhase.set("queued");
    scultaStage.set(null);
  });

  host.on<unknown>("sculta.progress", (event) => {
    const data = record(event);
    if (!mine(data)) return;
    scultaPhase.set("progress");
    scultaStage.set(stageOf(data?.stage));
  });

  host.on<unknown>("sculta.done", (event) => {
    const data = record(event);
    if (!mine(data)) return;
    scultaResults.set(parseAssets(data?.assets));
    scultaPhase.set("done");
    scultaStage.set(null);
    scultaFailure.set(null);
    refreshLibrary();
  });

  host.on<unknown>("sculta.error", (event) => {
    const data = record(event);
    if (!mine(data)) return;
    scultaFailure.set({ code: text(data?.code), message: text(data?.message) });
    scultaPhase.set("error");
    scultaStage.set(null);
  });

  host.on<unknown>("sculta.cancelled", (event) => {
    const data = record(event);
    if (!mine(data)) return;
    scultaPhase.set("cancelled");
    scultaStage.set(null);
  });
}
