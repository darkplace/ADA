import { computed, host, signal } from "nsh";
import { currentProject } from "./chat";
import { addMutationHandler, screen, selectedProject, t } from "./store";
import type { AppProjectKind, PipelineRun, PipelineStage, Project } from "./types";

export const APP_KINDS = ["web", "desktop", "game2d", "api", "video"] as const;

export function appKind(project: Project | null): AppProjectKind | null {
  const kind = project?.kind;
  return APP_KINDS.find((value) => value === kind) ?? null;
}

export function kindLabel(kind: AppProjectKind): string {
  switch (kind) {
    case "web": return t("builder.destination.Web");
    case "desktop": return t("builder.capability.desktop");
    case "game2d": return t("pipeline.game2d");
    case "api": return t("usage.quotaApi");
    case "video": return t("builder.mediaKind.video");
  }
}

export function phaseTitle(stage: PipelineStage): string {
  switch (stage.id) {
    case "brief": return t("builder.brief");
    case "spec": return t("pipeline.specification");
    case "scaffold": return t("pipeline.scaffold");
    case "implement": return t("pipeline.implementation");
    case "assets": return t("panel.viewer");
    case "verify": return t("pipeline.verification");
    case "package": return t("pipeline.package");
    default: return stage.title;
  }
}

export const pipelineProject = computed(() => screen() === "task" ? currentProject() : selectedProject());

export function currentPhase(run: PipelineRun | null | undefined): PipelineStage | null {
  if (run?.status === "abandoned") return null;
  return run?.stages.find((stage) => stage.status !== "passed") ?? null;
}

const pending = signal<string | null>(null);
const errors = signal<Record<string, string>>({});
export const pipelineBusy = () => pending() !== null;
export const pipelineError = (projectId: string) => errors()[projectId] ?? "";

type Request = { action: "pipeline.start"; projectId: string; fresh?: boolean }
  | { action: "pipeline.advance"; projectId: string; runId: string; taskId: string; ok: boolean };

function post({ action, projectId, ...data }: Request): void {
  if (pipelineBusy()) return;
  pending.set(projectId);
  errors.set({ ...errors(), [projectId]: "" });
  try {
    if (action === "pipeline.start") host.post("pipeline.start", { projectId, ...data });
    else host.post("pipeline.advance", data);
  } catch {
    pending.set(null);
    errors.set({ ...errors(), [projectId]: t("work.error") });
  }
}

export function startPipeline(projectId: string, fresh = false): void {
  post({ action: "pipeline.start", projectId, fresh });
}

export function confirmPhase(run: PipelineRun, taskId: string, ok: boolean): void {
  post({ action: "pipeline.advance", projectId: run.projectId, runId: run.id, taskId, ok });
}

addMutationHandler((result) => {
  if (result.action !== "pipeline.start" && result.action !== "pipeline.advance") return false;
  const projectId = pending();
  pending.set(null);
  if (projectId !== null && !result.ok) errors.set({ ...errors(), [projectId]: result.error });
  return true;
});
