// Builder backend: the coding agents the own harness detected and the one selected.
//
//   views → app   builder.backend.status
//                 builder.backend.configure { platform }
//   app → views   builder.backend  { state, name?, kind?, model?, configured, detected[], error? }
//
// The list comes from detection.agents (through builder.backend); there is no fixed catalog.
// configure saves the choice in `builderDefaults.backend` on the shell. One request at a time.
import { host, signal } from "nsh";
import { snapshot } from "./store";
import type { BuilderBackend, DetectionAgent } from "./types";

export interface BuilderBackendRow {
  id: string;
  name: string;
  kind: string;
  model?: string;
  needsKey: boolean;
  reason?: string;
  available: boolean;
}

const normalizeAlias = (value: string): string => value.toLowerCase().replace(/[^a-z0-9]+/g, "");

/** A saved choice or a status name matches any alias the detection gives the same agent. */
export function builderBackendMatches(row: BuilderBackendRow, value: string): boolean {
  const wanted = normalizeAlias(value);
  if (wanted === "") return false;
  return [row.id, row.name, row.model].some((alias) => alias !== undefined && normalizeAlias(alias) === wanted);
}

const asRecord = (value: unknown): Record<string, unknown> =>
  value !== null && typeof value === "object" && !Array.isArray(value) ? (value as Record<string, unknown>) : {};
const strOf = (value: unknown): string => (typeof value === "string" ? value : "");

/** Detected agents from `builder.backend.detected`, else from `snapshot.detection.agents`. */
export function builderBackendRows(
  backend: BuilderBackend | null | undefined,
  agents: DetectionAgent[] | undefined,
): BuilderBackendRow[] {
  const detected = Array.isArray(backend?.detected) ? backend.detected.map(asRecord) : [];
  if (detected.length > 0) {
    return detected
      .map((row): BuilderBackendRow | null => {
        const id = strOf(row.id) || strOf(row.model) || strOf(row.name);
        if (id === "") return null;
        const needsKey = row.needsKey === true;
        return {
          id,
          name: strOf(row.label) || strOf(row.name) || id,
          kind: strOf(row.kind) || "agent",
          model: strOf(row.model) || undefined,
          needsKey,
          reason: strOf(row.reason) || undefined,
          available: typeof row.available === "boolean" ? row.available : !needsKey,
        };
      })
      .filter((row): row is BuilderBackendRow => row !== null);
  }
  return (agents ?? [])
    .map((agent): BuilderBackendRow | null => {
      const id = typeof agent.id === "string" && agent.id !== "" ? agent.id : agent.name;
      if (typeof id !== "string" || id === "") return null;
      return {
        id,
        name: agent.name || id,
        kind: agent.kind === "api" ? "api" : "agent",
        needsKey: agent.needsKey === true,
        reason: typeof agent.reason === "string" && agent.reason !== "" ? agent.reason : undefined,
        available: agent.detected === true && agent.needsKey !== true,
      };
    })
    .filter((row): row is BuilderBackendRow => row !== null);
}

/** True when a coding agent can run a build right now. */
export function builderReady(): boolean {
  const backend = snapshot().builder?.backend;
  if (backend !== undefined && backend !== null) return backend.state === "ready";
  return (snapshot().detection?.agents ?? []).some((agent) => agent.detected === true && agent.needsKey !== true);
}

export type BuilderBackendState = "ready" | "missing" | "failed" | "checking";

export function builderBackendState(backend: BuilderBackend | null | undefined): BuilderBackendState {
  if (backend === undefined || backend === null) return "checking";
  if (backend.state === "ready" || backend.state === "missing" || backend.state === "failed") return backend.state;
  return "failed";
}

export function builderBackendError(backend: BuilderBackend | null | undefined): string {
  if (backend === undefined || backend === null) return "";
  const error = backend.error;
  if (typeof error === "string") return error;
  if (error !== null && typeof error === "object") {
    const message = (error as { message?: unknown }).message;
    if (typeof message === "string") return message;
  }
  return "";
}

/** True while a `builder.backend.status` or `.configure` request waits for its answer. */
export const builderBackendRefreshing = signal(false);
export const builderBackendBusy = signal(false);
/** The platform chosen in this session, shown while the snapshot catches up. */
export const builderBackendPicked = signal<string | null>(null);

const WINDOW_MS = 15_000;
let refreshTimer: ReturnType<typeof setTimeout> | null = null;
let configureTimer: ReturnType<typeof setTimeout> | null = null;
let asked = false;

function clearRefresh(): void {
  if (refreshTimer !== null) clearTimeout(refreshTimer);
  refreshTimer = null;
  builderBackendRefreshing.set(false);
}

function clearConfigure(): void {
  if (configureTimer !== null) clearTimeout(configureTimer);
  configureTimer = null;
  builderBackendBusy.set(false);
}

/** Asks the shell for the current backend once per session; keeps the snapshot's list fresh. */
export function ensureBuilderBackendStatus(): void {
  if (asked) return;
  asked = true;
  refreshBuilderBackend();
}

export function refreshBuilderBackend(): void {
  if (builderBackendRefreshing()) return;
  builderBackendRefreshing.set(true);
  try {
    host.post("builder.backend.status", null);
  } catch {
    clearRefresh();
    return;
  }
  refreshTimer = setTimeout(clearRefresh, WINDOW_MS);
}

/** The matching detected row for a saved backend name/model, if any. */
export function findBuilderBackendRow(rows: BuilderBackendRow[], value: string | undefined): BuilderBackendRow | undefined {
  if (value === undefined || value === "") return undefined;
  return rows.find((row) => builderBackendMatches(row, value));
}

export function configureBuilderBackend(platform: string): void {
  if (platform === "") return;
  builderBackendPicked.set(platform);
  if (builderBackendBusy()) return;
  builderBackendBusy.set(true);
  try {
    host.post("builder.backend.configure", { platform });
  } catch {
    clearConfigure();
    return;
  }
  configureTimer = setTimeout(clearConfigure, WINDOW_MS);
}

/** Clears the flight state when the shell answers through `builder.backend`. Call once from the root. */
export function connectBuilderBackend(): void {
  host.on<unknown>("builder.backend", () => {
    clearRefresh();
    clearConfigure();
  });
}
