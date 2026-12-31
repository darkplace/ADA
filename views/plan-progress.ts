// Shared progress model for the Progress panel and the chat cards: the newest plan between a
// `todos` event (`write_todos`) and a `working.memory` snapshot, grouped into sections.
import { eventsFor, isTurning } from "./chat";
import { snapshot, t } from "./store";
import type { TaskEventRow } from "./types";

export type PlanStepState = "done" | "running" | "paused" | "pending" | "failed";

export interface PlanStep {
  title: string;
  section: string;
  state: PlanStepState;
}

export interface PlanSection {
  title: string;
  steps: PlanStep[];
  done: number;
  total: number;
  running: number;
  paused: number;
  failed: number;
  current?: string;
  pct: number;
}

export interface PlanProgress {
  sections: PlanSection[];
  done: number;
  total: number;
  running: number;
  paused: number;
  failed: number;
  active: boolean;
  taskState: string;
  current?: string;
  currentSection?: string;
  pct: number;
}

/** Rounded percentage, clamped to 0..100 and 0 for an empty plan. */
export const planPercent = (done: number, total: number): number =>
  total > 0 ? Math.min(100, Math.max(0, Math.round((done / total) * 100))) : 0;

/** The state a person sees for a stored step status; stored `in_progress` is paused while inactive. */
export const planStateOf = (status: unknown, active = true): PlanStepState => {
  const value = String(status ?? "pending");
  return value === "completed"
    ? "done"
    : value === "in_progress"
      ? active
        ? "running"
        : "paused"
      : value === "failed"
        ? "failed"
        : "pending";
};

function generalLabel(): string {
  const key = "task.planSectionGeneral";
  const text = t(key);
  return text === key || text.trim() === "" ? "General" : text;
}

// A leading phase/stage ordinal such as `Fase 0:`, `Phase 2 -`, `Etapa 2.` or `Stage 1.ª`.
const SECTION_ORDINAL = /^(?:fase|phase|etapa|stage)\s*\d+(?:(?:\.\s*[ªº°])|(?:st|nd|rd|th)|[ªº°])?(?=\s*[:.\-–—)\]]|\s|$)/i;
const SECTION_SEPARATOR = /^\s*[:.\-–—)\]]*\s*/;

/** The display title of a stored section: plain titles stay, phase/stage ordinals are stripped. */
function sectionTitle(raw: string): string {
  const trimmed = raw.trim();
  if (trimmed === "") return generalLabel();
  if (!SECTION_ORDINAL.test(trimmed)) return trimmed;
  const rest = trimmed.replace(SECTION_ORDINAL, "").replace(SECTION_SEPARATOR, "").trim();
  return rest === "" ? generalLabel() : rest;
}

/** The raw step rows an event carries, or null when the event holds no plan. */
function rowsOf(event: TaskEventRow): unknown[] | null {
  const payload = event.payload;
  if (payload === null || typeof payload !== "object" || Array.isArray(payload)) return null;
  const row = payload as Record<string, unknown>;
  if (event.kind === "todos") return Array.isArray(row.output) ? row.output : null;
  if (event.kind === "working.memory") {
    if (Array.isArray(row.plan)) return row.plan;
    const nested = row.workingMemory;
    if (nested !== null && typeof nested === "object" && !Array.isArray(nested)) {
      const plan = (nested as Record<string, unknown>).plan;
      if (Array.isArray(plan)) return plan;
    }
  }
  return null;
}

function normalize(rows: unknown[], active: boolean): PlanStep[] {
  const steps: PlanStep[] = [];
  for (const item of rows) {
    if (item === null || typeof item !== "object") continue;
    const row = item as { content?: unknown; title?: unknown; status?: unknown; section?: unknown };
    const rawTitle = typeof row.content === "string" ? row.content : typeof row.title === "string" ? row.title : "";
    const title = rawTitle.trim();
    if (title === "") continue;
    const rawSection = typeof row.section === "string" ? row.section : "";
    steps.push({
      title,
      section: sectionTitle(rawSection),
      state: planStateOf(row.status, active),
    });
  }
  return steps;
}

/** The step a person is on: the running one, else the first pending, else the failed one, else the last. */
function currentOf(steps: PlanStep[]): PlanStep | undefined {
  return (
    steps.find((step) => step.state === "running") ??
    steps.find((step) => step.state === "pending") ??
    steps.find((step) => step.state === "failed") ??
    steps.at(-1)
  );
}

function sectionOf(title: string, steps: PlanStep[], active: boolean): PlanSection {
  const done = steps.filter((step) => step.state === "done").length;
  const running = steps.filter((step) => step.state === "running").length;
  const paused = steps.filter((step) => step.state === "paused").length;
  const failed = steps.filter((step) => step.state === "failed").length;
  const total = steps.length;
  const current = active ? currentOf(steps)?.title : undefined;
  return {
    title,
    steps,
    done,
    total,
    running,
    paused,
    failed,
    ...(current === undefined ? {} : { current }),
    pct: planPercent(done, total),
  };
}

function build(steps: PlanStep[], active: boolean, taskState: string): PlanProgress {
  if (steps.length === 0) {
    return { sections: [], done: 0, total: 0, running: 0, paused: 0, failed: 0, active, taskState, pct: 0 };
  }
  const grouped = new Map<string, PlanStep[]>();
  for (const step of steps) {
    const list = grouped.get(step.section);
    if (list === undefined) grouped.set(step.section, [step]);
    else list.push(step);
  }
  const sections = [...grouped.entries()].map(([title, list]) => sectionOf(title, list, active));
  const done = sections.reduce((sum, section) => sum + section.done, 0);
  const running = sections.reduce((sum, section) => sum + section.running, 0);
  const paused = sections.reduce((sum, section) => sum + section.paused, 0);
  const total = sections.reduce((sum, section) => sum + section.total, 0);
  const failed = steps.filter((step) => step.state === "failed").length;
  const currentStep = active ? currentOf(steps) : undefined;
  return {
    sections,
    done,
    total,
    running,
    paused,
    failed,
    active,
    taskState,
    ...(currentStep === undefined ? {} : { current: currentStep.title, currentSection: currentStep.section }),
    pct: planPercent(done, total),
  };
}

/**
 * The task's plan: the newest non-empty plan between `todos` (`payload.output`) and
 * `working.memory` (`payload.plan` or `payload.workingMemory.plan`), grouped by the normalized
 * section title in the order each section first appears. Steps with no section or an empty
 * remainder after a phase/stage ordinal land under the translated General label.
 */
export function planFor(taskId: string): PlanProgress {
  if (taskId === "") return build([], false, "");
  const active = isTurning(taskId);
  const taskState = snapshot().tasks.find((task) => task.id === taskId)?.state ?? "";
  const events = eventsFor(taskId)
    .filter((event) => event.kind === "todos" || event.kind === "working.memory")
    .slice()
    .sort((left, right) => right.id - left.id);
  for (const event of events) {
    const rows = rowsOf(event);
    if (rows === null || rows.length === 0) continue;
    const steps = normalize(rows, active);
    if (steps.length > 0) return build(steps, active, taskState);
  }
  return build([], active, taskState);
}
