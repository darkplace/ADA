import { effect, host, signal, untracked } from "nsh";
import { currentTask, isTurning, taskSaveBody } from "./chat";
import { addMutationHandler, clearPendingAgent, dismissNotice, go, notice, openTaskView, pairForDisplay, removeTaskTab, saveSettings, screen, selectedTaskId, setPendingAgent, settings, snapshot, t } from "./store";
import type { Mutation } from "./types";

// The header actions and the goal of the open task. The views only collect the request and post it;
// the shell checks it, writes it and answers with a snapshot and then an `ada.mutation`.

export type TaskAction = "export" | "cancel" | "retry" | "delete";

const COMMANDS: Record<TaskAction, string> = {
  export: "ada.task.export",
  cancel: "ada.task.cancel",
  retry: "ada.task.retry",
  delete: "ada.task.delete",
};

const ACTION_BY_COMMAND = new Map<string, TaskAction>(
  (Object.keys(COMMANDS) as TaskAction[]).map((action) => [COMMANDS[action], action]),
);

/** The shell always answers; this only frees the controls when it is gone. */
const ANSWER_WINDOW_MS = 15000;

/** The states the header's actions look at, as the legacy `lib/store` and `lib/chat` list them. */
const TURN_STATES = ["pending", "running", "waiting"];
const RETRY_STATES = ["interrupted", "failed", "cancelled"];

/** A turn is under way: Cancel is offered and Close, Retry and Delete are not. */
export const isTurnLive = (state: string, turning: boolean): boolean => turning || TURN_STATES.includes(state);
/** The conversation is open with no turn under way. */
export const canCloseTask = (state: string, turning: boolean): boolean =>
  !turning && (state === "awaiting-user" || state === "stopped");
export const canRetryTask = (state: string, turning: boolean): boolean => !turning && RETRY_STATES.includes(state);
export const canDeleteTask = (state: string, turning: boolean): boolean => !isTurnLive(state, turning);
/** Set goal is for a task with no goal and no turn under way. */
export const canSetGoal = (hasGoal: boolean, state: string, turning: boolean): boolean => !hasGoal && !isTurnLive(state, turning);

/** Clears the in-memory permission grants of a task without restarting the app. */
export const clearingPermissions = signal(false);

export function clearTaskPermissions(taskId: string): void {
  if (!taskId || clearingPermissions()) return;
  taskActionError.set(null);
  dismissNotice();
  clearingPermissions.set(true);
  try {
    host.post("ada.task.permissions.clear", { taskId });
  } catch {
    clearingPermissions.set(false);
  }
}

const agentSaving = new Set<string>();

/** Saves the task with the provider and model the person picked; the composer shows them at once. */
export function setTaskAgent(provider: string, model: string): void {
  const task = currentTask();
  if (task === null || isTurning(task.id)) return;
  taskActionError.set(null);
  const pair = pairForDisplay(provider, model);
  try {
    host.post("ada.task.save", taskSaveBody(task, pair));
    agentSaving.add(task.id);
    setPendingAgent("task", task.id, pair.provider, pair.model);
  } catch {
    clearPendingAgent("task", task.id);
    taskActionError.set(t("work.error"));
  }
}

/** The task whose deletion is waiting for the confirmation dialog. */
export const deleteTarget = signal<string | null>(null);
export const taskBusy = signal<TaskAction | null>(null);
export const taskActionError = signal<string | null>(null);

let busyTimer: ReturnType<typeof setTimeout> | null = null;

function idleAction(): void {
  if (busyTimer !== null) clearTimeout(busyTimer);
  busyTimer = null;
  taskBusy.set(null);
}

export function runTaskAction(action: TaskAction, id: string): void {
  if (taskBusy() !== null) return;
  taskActionError.set(null);
  dismissNotice();
  taskBusy.set(action);
  try {
    host.post(COMMANDS[action], { id });
  } catch {
    idleAction();
    taskActionError.set(t("work.error"));
    return;
  }
  busyTimer = setTimeout(() => {
    if (taskBusy() === null) return;
    idleAction();
    taskActionError.set(t("work.error"));
  }, ANSWER_WINDOW_MS);
}

/** Delete opens the confirmation dialog unless `settings.confirmDelete === false`, in which case it deletes at once. */
export function requestDelete(id: string): void {
  if (settings().confirmDelete === false) {
    deleteTarget.set(null);
    runTaskAction("delete", id);
    return;
  }
  deleteTarget.set(id);
}

export function cancelDelete(): void {
  deleteTarget.set(null);
}

export function confirmDelete(): void {
  const id = deleteTarget();
  deleteTarget.set(null);
  if (id !== null) runTaskAction("delete", id);
}

function finishAction(action: TaskAction, result: Mutation): void {
  idleAction();
  if (!result.ok) {
    taskActionError.set(result.error);
    return;
  }
  switch (action) {
    case "export":
      notice.set({ text: `${t("tvExported")}: ${result.path ?? result.label}` });
      break;
    case "cancel":
      notice.set({ text: t("tvCancelled") });
      break;
    case "retry":
      notice.set({ text: t("tvRetried") });
      // The snapshot with the new task came first, so it can be opened.
      openTaskView(result.id);
      break;
    case "delete":
      notice.set({ text: t("tvDeleted") });
      removeTaskTab(result.id);
      if (selectedTaskId() === result.id) selectedTaskId.set(null);
      if (screen() === "task") {
        go("tasks");
      }
      break;
  }
}

// ---- Counters --------------------------------------------------------------------------------

export interface Counters {
  calls: number;
  delegations: number;
}

/**
 * Model calls and delegations of the open task, as the shell counted them from its events. Null
 * when the shell could not read them: the header then shows a dash, never a made-up zero.
 */
export function counters(): Counters | null {
  const task = currentTask();
  const open = snapshot().openTask;
  return task !== null && open?.id === task.id ? (open.counters ?? null) : null;
}

// ---- Goal ------------------------------------------------------------------------------------

export interface GoalDraft {
  objective: string;
  budget: string;
  turns: string;
}

export interface GoalTemplate {
  id: string;
  name: string;
  objective: string;
  tokenBudget: number;
  createdAt?: number;
}

export const goalEditing = signal(false);
export const goalDraft = signal<GoalDraft>({ objective: "", budget: "0", turns: "20" });
export const goalError = signal<string | null>(null);
export const goalSaving = signal(false);
export const selectedGoalTemplateId = signal("");

let goalTimer: ReturnType<typeof setTimeout> | null = null;

export function goalTemplatesList(): GoalTemplate[] {
  const raw = settings().goalTemplates;
  if (!Array.isArray(raw)) return [];
  return raw.flatMap((entry): GoalTemplate[] => {
    if (entry === null || typeof entry !== "object") return [];
    const item = entry as Record<string, unknown>;
    if (typeof item.id !== "string" || typeof item.name !== "string" || typeof item.objective !== "string") return [];
    const tokenBudget = typeof item.tokenBudget === "number" && Number.isFinite(item.tokenBudget) ? item.tokenBudget : 0;
    return [{
      id: item.id,
      name: item.name,
      objective: item.objective,
      tokenBudget,
      ...(typeof item.createdAt === "number" ? { createdAt: item.createdAt } : {}),
    }];
  });
}

export function applyGoalTemplate(templateId: string): void {
  selectedGoalTemplateId.set(templateId);
  const template = goalTemplatesList().find((item) => item.id === templateId);
  if (template === undefined) return;
  goalDraft.set({
    ...goalDraft(),
    objective: template.objective,
    budget: String(template.tokenBudget),
  });
}

export function saveGoalTemplate(): void {
  const objective = goalDraft().objective.trim();
  if (objective === "") return;
  const parsedBudget = wholeNumber(goalDraft().budget);
  const tokenBudget = parsedBudget ?? 0;
  const id = `tpl-${Date.now()}`;
  const name = objective.split("\n")[0].slice(0, 60);
  const next: GoalTemplate = { id, name, objective, tokenBudget, createdAt: Date.now() };
  saveSettings({ goalTemplates: [...goalTemplatesList(), next] });
  selectedGoalTemplateId.set(id);
}

export function deleteGoalTemplate(): void {
  const id = selectedGoalTemplateId();
  if (id === "") return;
  saveSettings({ goalTemplates: goalTemplatesList().filter((item) => item.id !== id) });
  selectedGoalTemplateId.set("");
}

/** The turn limit the settings allow, and the one a new goal starts with. */
export function goalTurnRange(): [number, number] {
  const range = snapshot().settingsChoices.ranges.goalMaxTurns;
  return range === undefined ? [1, 200] : [range[0], range[1]];
}

function defaultTurns(): number {
  const stored = snapshot().settings.goalMaxTurns;
  return typeof stored === "number" && Number.isFinite(stored) ? stored : 20;
}

export function openGoalEdit(): void {
  const task = currentTask();
  const goal = task?.goal ?? null;
  goalDraft.set({
    objective: goal?.objective ?? task?.request ?? "",
    budget: String(goal?.tokenBudget ?? 0),
    turns: String(goal?.maxTurns ?? defaultTurns()),
  });
  selectedGoalTemplateId.set("");
  goalError.set(null);
  goalEditing.set(true);
}

export function cancelGoalEdit(): void {
  goalEditing.set(false);
  goalError.set(null);
}

export function setGoalField(key: keyof GoalDraft, value: string): void {
  goalDraft.set({ ...goalDraft(), [key]: value });
}

function wholeNumber(text: string): number | null {
  const clean = text.trim();
  return /^\d+$/.test(clean) ? Number(clean) : null;
}

function postGoal(taskId: string, goal: Record<string, unknown> | null): void {
  const task = currentTask();
  if (task === null || task.id !== taskId) return;
  goalError.set(null);
  goalSaving.set(true);
  try {
    host.post("ada.task.save", taskSaveBody(task, { goal }));
  } catch {
    goalSaving.set(false);
    goalError.set(t("work.error"));
    return;
  }
  goalTimer = setTimeout(() => {
    if (!goalSaving()) return;
    goalSaving.set(false);
    goalError.set(t("work.error"));
  }, ANSWER_WINDOW_MS);
}

/** Clears the task's goal (`goal: null`) when no turn is running. */
export function clearGoal(): void {
  const task = currentTask();
  if (task === null || task.goal === null || goalSaving() || isTurning(task.id)) return;
  postGoal(task.id, null);
}

/** Validates the inline form and saves the goal with the task. Nothing is posted when a value is wrong. */
export function saveGoal(): void {
  const task = currentTask();
  if (task === null || goalSaving() || isTurning(task.id)) return;
  const draft = goalDraft();
  const objective = draft.objective.trim();
  if (objective === "") {
    goalError.set(t("tvGoalErrObjective"));
    return;
  }
  const budget = wholeNumber(draft.budget);
  if (budget === null) {
    goalError.set(t("tvGoalErrBudget"));
    return;
  }
  const [min, max] = goalTurnRange();
  const turns = wholeNumber(draft.turns);
  if (turns === null || turns < min || turns > max) {
    goalError.set(t("tvGoalErrTurns").replace("{min}", String(min)).replace("{max}", String(max)));
    return;
  }
  // Saving puts a paused goal back to work, the way editing a goal does in the legacy app.
  const status = task.goal?.status === "paused" ? "paused" : "active";
  postGoal(task.id, { objective, tokenBudget: budget, maxTurns: turns, status });
}

/** Pauses an active goal or resumes a paused one; every other status is the shell's to change. */
export function toggleGoalPause(): void {
  const task = currentTask();
  const goal = task?.goal ?? null;
  if (task === null || goal === null || goalSaving() || isTurning(task.id)) return;
  if (goal.status !== "active" && goal.status !== "paused") return;
  postGoal(task.id, {
    objective: goal.objective,
    tokenBudget: goal.tokenBudget,
    maxTurns: goal.maxTurns,
    status: goal.status === "paused" ? "active" : "paused",
  });
}

function finishGoal(result: Mutation): void {
  if (goalTimer !== null) clearTimeout(goalTimer);
  goalTimer = null;
  goalSaving.set(false);
  if (!result.ok) {
    goalError.set(result.error);
    return;
  }
  goalEditing.set(false);
  goalError.set(null);
  notice.set({ text: t("tvGoalSaved") });
}

// Another task on screen starts clean: no half-edited goal, open menu or old error carries over.
effect(() => {
  selectedTaskId();
  untracked(() => {
    goalEditing.set(false);
    goalError.set(null);
      taskActionError.set(null);
  });
});

host.on<{ ok?: unknown; taskId?: unknown; error?: unknown }>("ada.task.permissions.clear", (data) => {
  clearingPermissions.set(false);
  if (data?.ok === false && typeof data.error === "string" && data.error) {
    taskActionError.set(data.error);
  }
});

addMutationHandler((result) => {
  const action = ACTION_BY_COMMAND.get(result.action);
  if (action !== undefined) {
    finishAction(action, result);
    return true;
  }
  if (result.action === "ada.task.permissions.clear") {
    clearingPermissions.set(false);
    if (!result.ok) taskActionError.set(result.error);
    return true;
  }
  if (result.action === "ada.task.save" && goalSaving()) {
    finishGoal(result);
    return true;
  }
  if (result.action === "ada.task.save") {
    if (result.ok) {
      agentSaving.delete(result.id);
      return false;
    }
    if (agentSaving.size > 0) {
      for (const id of agentSaving) clearPendingAgent("task", id);
      agentSaving.clear();
      taskActionError.set(result.error !== "" ? result.error : t("work.error"));
      return true;
    }
  }
  return false;
});
