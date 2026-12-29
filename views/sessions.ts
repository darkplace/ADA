import { host, signal } from "nsh";
import { t } from "./store";

/** What `ada.sessions.prune.preview` counted under the stored retention settings. */
export interface PrunePreview {
  days: number;
  action: "archive" | "delete";
  eligible: number;
  autoDeleteEnabled: boolean;
}

export interface PruneResult extends PrunePreview {
  archived: number;
  deleted: number;
}

export type PruneStep = "idle" | "previewing" | "confirm" | "running" | "done" | "error";

export interface PruneState {
  step: PruneStep;
  preview: PrunePreview | null;
  result: PruneResult | null;
  error: string | null;
}

const IDLE: PruneState = { step: "idle", preview: null, result: null, error: null };

/** The Clean up now flow of Settings → Sessions → Retention. Nothing is written before `confirm`. */
export const prune = signal<PruneState>(IDLE);
export const pruneBusy = (): boolean => prune().step === "previewing" || prune().step === "running";

let nextRid = 1;
/** The request whose answer is awaited; an older answer is ignored. */
let waiting = -1;

function send(name: string, body: Record<string, unknown>, step: PruneStep): void {
  const rid = nextRid++;
  waiting = rid;
  prune.set({ ...prune(), step, error: null });
  try {
    host.post(name, { rid, ...body });
  } catch {
    waiting = -1;
    prune.set({ ...prune(), step: "error", error: t("panelNoHost") });
    return;
  }
  setTimeout(() => {
    if (waiting === rid) {
      waiting = -1;
      prune.set({ ...prune(), step: "error", error: t("panelNoAnswer") });
    }
  }, 10_000);
}

/** First press: asks the shell how many tasks the stored window covers. No write. */
export function previewPrune(): void {
  if (pruneBusy()) return;
  prune.set(IDLE);
  send("ada.sessions.prune.preview", {}, "previewing");
}

/** Second press: the only place the execute post is made, and it always carries `confirm: true`. */
export function confirmPrune(): void {
  const current = prune();
  if (current.step !== "confirm" || (current.preview?.eligible ?? 0) === 0) return;
  send("ada.sessions.prune", { confirm: true }, "running");
}

export function cancelPrune(): void {
  if (pruneBusy()) return;
  waiting = -1;
  prune.set(IDLE);
}

/** Host event for the answers. Call once from the root. */
export function connectSessions(): void {
  host.on<{ rid?: unknown; op?: unknown; ok?: unknown; data?: unknown; error?: unknown }>("ada.sessions.prune.reply", (reply) => {
    if (typeof reply?.rid !== "number" || reply.rid !== waiting) return;
    waiting = -1;
    if (reply.ok !== true) {
      prune.set({ ...prune(), step: "error", error: typeof reply.error === "string" ? reply.error : t("panelNoAnswer") });
      return;
    }
    if (reply.op === "prune") prune.set({ ...prune(), step: "done", result: reply.data as PruneResult, error: null });
    else prune.set({ step: "confirm", preview: reply.data as PrunePreview, result: null, error: null });
  });
}
