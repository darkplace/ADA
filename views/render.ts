import { host, signal } from "nsh";
import { refreshLibrary } from "./library";

export type RenderFormat = "png" | "webm";

interface RenderState {
  html: string;
  fps: number | null;
  frames: number | null;
  format: RenderFormat;
  picking: boolean;
  phase: "idle" | "running" | "cancelling" | "done" | "cancelled" | "error";
  jobId: string;
  frame: number;
  total: number;
  preview: string | null;
  path: string | null;
}

const INITIAL: RenderState = {
  html: "", fps: 30, frames: 30, format: "png", picking: false,
  phase: "idle", jobId: "", frame: 0, total: 0, preview: null, path: null,
};
const projects = signal<Record<string, RenderState>>({});
let sequence = 0;

export const renderState = (projectId: string): RenderState => projects()[projectId] ?? INITIAL;
export const renderBusy = (state: RenderState): boolean =>
  state.phase === "running" || state.phase === "cancelling";

export function updateRender(projectId: string, patch: Partial<RenderState>): void {
  projects.set({ ...projects(), [projectId]: { ...renderState(projectId), ...patch } });
}

function post(projectId: string, action: string, payload: Record<string, unknown>): void {
  try {
    host.post(action, { projectId, ...payload });
  } catch {
    updateRender(projectId, { picking: false, phase: "error", path: null, preview: null });
  }
}

export function pickHtml(projectId: string, title: string): void {
  if (renderState(projectId).picking) return;
  updateRender(projectId, { picking: true });
  post(projectId, "render.pick", { title });
}

function positiveInteger(value: number | null): value is number {
  return value !== null && Number.isInteger(value) && value > 0 && value <= 0xffffffff;
}

export function canRender(state: RenderState): boolean {
  return !renderBusy(state) && !state.picking && state.html.trim() !== ""
    && positiveInteger(state.fps) && positiveInteger(state.frames);
}

export function startRender(projectId: string): void {
  const state = renderState(projectId);
  if (!canRender(state) || state.frames === null) return;
  const jobId = `render-${Date.now()}-${++sequence}`;
  updateRender(projectId, {
    jobId, phase: "running", frame: 0, total: state.frames, path: null, preview: null,
  });
  post(projectId, "render.start", {
    jobId, html: state.html, fps: state.fps, frames: state.frames, format: state.format,
  });
}

export function cancelRender(projectId: string): void {
  const state = renderState(projectId);
  if (state.phase !== "running") return;
  updateRender(projectId, { phase: "cancelling" });
  post(projectId, "render.cancel", { jobId: state.jobId });
}

interface JobEvent {
  projectId: string;
  jobId: string;
}

function active(event: JobEvent): boolean {
  if (typeof event?.projectId !== "string" || typeof event.jobId !== "string") return false;
  const state = renderState(event.projectId);
  return state.jobId === event.jobId && renderBusy(state);
}

export function connectRender(): void {
  host.on<{ projectId: string; ok: boolean; paths?: string[] }>("render.picked", (event) => {
    if (typeof event?.projectId !== "string" || !renderState(event.projectId).picking) return;
    const path = event.paths?.[0];
    updateRender(event.projectId, {
      picking: false,
      ...(typeof path === "string" ? { html: path } : {}),
      ...(!event.ok ? { phase: "error" } : {}),
    });
  });
  host.on<JobEvent & { frame: number; total: number; preview?: string }>("render.progress", (event) => {
    if (!active(event)) return;
    updateRender(event.projectId, {
      frame: event.frame, total: event.total,
      ...(typeof event.preview === "string" ? { preview: event.preview } : {}),
    });
  });
  host.on<JobEvent & { path: string; preview: string }>("render.done", (event) => {
    if (!active(event)) return;
    updateRender(event.projectId, { phase: "done", path: event.path, preview: event.preview });
    refreshLibrary();
  });
  host.on<JobEvent>("render.cancelled", (event) => {
    if (active(event)) updateRender(event.projectId, { phase: "cancelled", preview: null });
  });
  host.on<JobEvent>("render.error", (event) => {
    if (active(event)) updateRender(event.projectId, { phase: "error", preview: null });
  });
}
