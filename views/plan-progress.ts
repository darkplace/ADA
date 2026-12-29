// Shared progress model for the Progress panel and the chat cards: the newest plan between a
// `todos` event (`write_todos`) and a `working.memory` snapshot, grouped into sections.
import { eventsFor } from "./chat";
import { t } from "./store";
import type { TaskEventRow } from "./types";

export type PlanStepState = "done" | "running" | "pending" | "failed";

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
  current?: string;
  pct: number;
}

export interface PlanProgress {
  sections: PlanSection[];
  done: number;
  total: number;
  running: number;
  current?: string;
  currentSection?: string;
  pct: number;
}

/** Rounded percentage, clamped to 0..100 and 0 for an empty plan. */
export const planPercent = (done: number, total: number): number =>
  total > 0 ? Math.min(100, Math.max(0, Math.round((done / total) * 100))) : 0;

/** The state a person sees for a stored step status. */
export const planStateOf = (status: unknown): PlanStepState => {
  const value = String(status ?? "pending");
  return value === "completed" ? "done" : value === "in_progress" ? "running" : value === "failed" ? "failed" : "pending";
};

function generalLabel(): string {
  const key = "task.planSectionGeneral";
  const text = t(key);
  return text === key || text.trim() === "" ? "General" : text;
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

function normalize(rows: unknown[]): PlanStep[] {
  const general = generalLabel();
  const steps: PlanStep[] = [];
  for (const item of rows) {
    if (item === null || typeof item !== "object") continue;
    const row = item as { content?: unknown; title?: unknown; status?: unknown; section?: unknown };
    const rawTitle = typeof row.content === "string" ? row.content : typeof row.title === "string" ? row.title : "";
    const title = rawTitle.trim();
    if (title === "") continue;
    const rawSection = typeof row.section === "string" ? row.section.trim() : "";
    steps.push({
      title,
      section: rawSection === "" ? general : rawSection,
      state: planStateOf(row.status),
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

function sectionOf(title: string, steps: PlanStep[]): PlanSection {
  const done = steps.filter((step) => step.state === "done").length;
  const running = steps.filter((step) => step.state === "running").length;
  const total = steps.length;
  const current = currentOf(steps)?.title;
  return {
    title,
    steps,
    done,
    total,
    running,
    ...(current === undefined ? {} : { current }),
    pct: planPercent(done, total),
  };
}

function build(steps: PlanStep[]): PlanProgress {
  if (steps.length === 0) return { sections: [], done: 0, total: 0, running: 0, pct: 0 };
  const grouped = new Map<string, PlanStep[]>();
  for (const step of steps) {
    const list = grouped.get(step.section);
    if (list === undefined) grouped.set(step.section, [step]);
    else list.push(step);
  }
  const sections = [...grouped.entries()].map(([title, list]) => sectionOf(title, list));
  const done = sections.reduce((sum, section) => sum + section.done, 0);
  const running = sections.reduce((sum, section) => sum + section.running, 0);
  const total = sections.reduce((sum, section) => sum + section.total, 0);
  const currentStep = currentOf(steps);
  return {
    sections,
    done,
    total,
    running,
    ...(currentStep === undefined ? {} : { current: currentStep.title, currentSection: currentStep.section }),
    pct: planPercent(done, total),
  };
}

/**
 * The task's plan: the newest non-empty plan between `todos` (`payload.output`) and
 * `working.memory` (`payload.plan` or `payload.workingMemory.plan`), grouped by section in the
 * order each section first appears. Steps with no section land under the translated General label.
 */
export function planFor(taskId: string): PlanProgress {
  if (taskId === "") return build([]);
  const events = eventsFor(taskId)
    .filter((event) => event.kind === "todos" || event.kind === "working.memory")
    .slice()
    .sort((left, right) => right.id - left.id);
  for (const event of events) {
    const rows = rowsOf(event);
    if (rows === null || rows.length === 0) continue;
    const steps = normalize(rows);
    if (steps.length > 0) return build(steps);
  }
  return build([]);
}
