// Shared honest goal-audit state for the Progress panel and the TaskView GoalCard: the persisted
// `lastAudit` record together with the latest audit event (`goal.audit`, `goal.auditSkipped`,
// `goal.auditFailed`), so both views agree and never invent a verdict.
import { eventsFor } from "./chat";
import { fmtDate } from "./format";
import { t } from "./store";
import type { TaskEventRow, TaskGoal, TaskGoalAudit } from "./types";

export type GoalAuditState =
  | { kind: "model"; at: number; progress: boolean; complete: boolean; reason: string; model: string }
  | { kind: "skipped"; at: number; reason: string }
  | { kind: "failed"; at: number; reason: string }
  | { kind: "status"; reason: string }
  | { kind: "pending" };

const AUDIT_EVENT_KINDS = new Set(["goal.audit", "goal.auditSkipped", "goal.auditFailed"]);

const clean = (value: unknown): string => (typeof value === "string" ? value.trim() : "");

function auditFromPayload(event: TaskEventRow | null | undefined): TaskGoalAudit | undefined {
  const payload = event?.payload;
  if (payload === null || typeof payload !== "object" || Array.isArray(payload)) return undefined;
  const goal = (payload as Record<string, unknown>).goal;
  if (goal === null || typeof goal !== "object" || Array.isArray(goal)) return undefined;
  const raw = (goal as Record<string, unknown>).lastAudit;
  if (raw === null || typeof raw !== "object" || Array.isArray(raw)) return undefined;
  const audit = raw as Record<string, unknown>;
  return {
    at: typeof audit.at === "number" ? audit.at : 0,
    progress: audit.progress === true,
    complete: audit.complete === true,
    reason: clean(audit.reason),
    model: clean(audit.model),
  };
}

function modelState(audit: TaskGoalAudit): GoalAuditState {
  return {
    kind: "model",
    at: typeof audit.at === "number" ? audit.at : 0,
    progress: audit.progress === true,
    complete: audit.complete === true,
    reason: clean(audit.reason),
    model: clean(audit.model),
  };
}

function pendingOrStatus(goal: TaskGoal | null | undefined): GoalAuditState {
  const status = goal?.status ?? "";
  const reason = clean(goal?.statusReason);
  if ((status === "budgetLimited" || status === "blocked") && reason !== "") return { kind: "status", reason };
  return { kind: "pending" };
}

/** The newest audit event of a task, or null when the loaded events carry none. */
export function latestGoalAuditEvent(taskId: string): TaskEventRow | null {
  if (taskId === "") return null;
  const events = eventsFor(taskId);
  for (let index = events.length - 1; index >= 0; index -= 1) {
    const event = events[index];
    if (event !== undefined && AUDIT_EVENT_KINDS.has(event.kind)) return event;
  }
  return null;
}

/** Honest audit state from a goal row and the latest goal-audit event. */
export function deriveGoalAudit(goal: TaskGoal | null | undefined, latestEvent: TaskEventRow | null | undefined): GoalAuditState {
  const audit = goal?.lastAudit;
  const event = latestEvent ?? null;
  if (event?.kind === "goal.auditSkipped" || event?.kind === "goal.auditFailed") {
    const kind = event.kind === "goal.auditFailed" ? "failed" : "skipped";
    const fromPayload = auditFromPayload(event);
    const fresh = audit !== undefined && clean(audit.model) === "" ? audit : fromPayload !== undefined && fromPayload.model === "" ? fromPayload : undefined;
    const reason = clean(fresh?.reason) || clean(event.summary) || clean(audit?.reason);
    const at = fresh !== undefined && typeof fresh.at === "number" && fresh.at > 0 ? fresh.at : typeof event.at === "number" ? event.at : 0;
    return { kind, at, reason };
  }
  if (event?.kind === "goal.audit") {
    const record = audit ?? auditFromPayload(event);
    if (record !== undefined) return modelState(record);
    return pendingOrStatus(goal);
  }
  if (audit !== undefined) {
    if (clean(audit.model) !== "") return modelState(audit);
    return { kind: "skipped", at: typeof audit.at === "number" ? audit.at : 0, reason: clean(audit.reason) };
  }
  return pendingOrStatus(goal);
}

/** The task's live audit state: reactive to snapshot and event updates. */
export function goalAuditFor(taskId: string, goal: TaskGoal | null | undefined): GoalAuditState {
  return deriveGoalAudit(goal, latestGoalAuditEvent(taskId));
}

export function goalAuditOutcome(state: GoalAuditState): string {
  if (state.kind === "skipped") return t("goal.auditSkippedLabel");
  if (state.kind === "failed") return t("goal.auditFailedLabel");
  return "";
}

export function goalAuditVerdict(state: GoalAuditState): string {
  if (state.kind !== "model") return "";
  return `${t("task.progress")}: ${state.progress ? t("common.yes") : t("common.no")} · ${t("goal.status.complete")}: ${state.complete ? t("common.yes") : t("common.no")}`;
}

export function goalAuditPending(state: GoalAuditState): string {
  return state.kind === "pending" ? t("task.goalAuditEmpty") : "";
}

const REASON_EXPERIENCE_OFF = "The experience block is off, so the goal was not audited.";
const REASON_CANCELLED = "The turn was cancelled before the goal audit.";
const REASON_FAILED = "The turn failed before the goal audit.";
const REASON_FAILED_PREFIX = "The turn failed before the goal audit:";

/** The known fixed host sentences (`crates/ada-app/src/chat/goal.rs`) that are localized. */
export type GoalAuditReasonKind = "unknown" | "experienceOff" | "cancelled" | "failed";

function rawAuditReason(state: GoalAuditState): string {
  if (state.kind !== "skipped" && state.kind !== "failed") return "";
  return clean(state.reason);
}

function failedDetail(reason: string): string | null {
  if (!reason.startsWith(REASON_FAILED_PREFIX)) return null;
  return reason.slice(REASON_FAILED_PREFIX.length).replace(/^\s+/, "");
}

/** Which known fixed reason a skipped or failed audit carries; unknown text stays unknown. */
export function goalAuditReasonKind(state: GoalAuditState): GoalAuditReasonKind {
  const reason = rawAuditReason(state);
  if (reason === REASON_EXPERIENCE_OFF) return "experienceOff";
  if (reason === REASON_CANCELLED) return "cancelled";
  if (reason === REASON_FAILED || failedDetail(reason) !== null) return "failed";
  return "unknown";
}

/** Whether the audit was skipped because background inference (`experienceOptIn`) is off. */
export function goalAuditExperienceOff(state: GoalAuditState): boolean {
  return goalAuditReasonKind(state) === "experienceOff";
}

export function goalAuditReason(state: GoalAuditState): string {
  if (state.kind === "pending" || state.kind === "status") return "";
  const reason = clean(state.reason);
  const kind = goalAuditReasonKind(state);
  if (kind === "experienceOff") return t("goal.auditReasonExperienceOff");
  if (kind === "cancelled") return t("goal.auditReasonCancelled");
  if (kind === "failed") {
    const detail = failedDetail(reason);
    if (detail === null || detail === "") return t("goal.auditReasonFailed");
    return t("goal.auditReasonFailedDetail").split("{detail}").join(detail);
  }
  return reason;
}

/** The recorded status reason of an unaudited terminal goal, or empty. */
export function goalAuditStatusReason(state: GoalAuditState): string {
  return state.kind === "status" ? clean(state.reason) : "";
}

export function goalAuditTime(state: GoalAuditState): string {
  if (state.kind === "model" || state.kind === "skipped" || state.kind === "failed") {
    return typeof state.at === "number" && state.at > 0 ? fmtDate(state.at) : "";
  }
  return "";
}

export function goalAuditModel(state: GoalAuditState): string {
  return state.kind === "model" ? clean(state.model) : "";
}

function joinParts(parts: readonly string[]): string {
  return parts.map((part) => part.trim()).filter((part) => part !== "").join(" · ");
}

/** Time and model for a model audit, with no dangling separator when the model is empty. */
export function goalAuditMeta(state: GoalAuditState): string {
  return joinParts([goalAuditTime(state), goalAuditModel(state)]);
}

/** One-line honest audit state for the TaskView `goal-last-audit` row. */
export function goalAuditLine(state: GoalAuditState): string {
  const text = joinParts([
    goalAuditOutcome(state),
    goalAuditVerdict(state),
    goalAuditPending(state),
    goalAuditStatusReason(state),
    goalAuditReason(state),
    goalAuditTime(state),
    goalAuditModel(state),
  ]);
  return text === "" ? t("task.goalAuditEmpty") : text;
}
