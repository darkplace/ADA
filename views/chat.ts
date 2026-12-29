import { computed, effect, host, keymap, signal, untracked } from "nsh";
import { screen, selectedTaskId, settingBool, settingStr, snapshot, t } from "./store";
import type { Answer, Attachment, ChatMessage, ChatQuestion, ChatRefusal, Patch, PatchFile, PatchState, RefusalAlternative, Task, TaskContext, TaskEventRow, TaskHistoryPage, TaskPlanGenerateReply, TaskQuestion } from "./types";

export interface Draft {
  attachments?: PendingAttachment[];
  user: string;
  assistant: string;
}

export interface Row {
  attachments?: PendingAttachment[];
  id: string;
  /** The task the row belongs to: what a control inside it saves its state against. */
  taskId?: string;
  role: string;
  body: string;
  createdAt: number | null;
  evidenceCount: number;
  draft: boolean;
  /** The state a stored message's own controls keep (`ada.chat.context.set`); `{}` when none. */
  context?: Record<string, unknown>;
  /** Present on tool cards, live or persisted. */
  tool?: ToolCard;
}

/** What a tool card shows. `name` is empty when only a persisted row is known and it stored no tool. */
export interface ToolCard {
  callId: string;
  name: string;
  status: ToolStatus | "";
  summary: string;
}

export type ToolStatus = "started" | "finished" | "denied";

export interface Approval {
  callId: string;
  tool: string;
  summary: string;
  category: string;
  detail: string;
  argsHash: string;
  risk?: "low" | "medium" | "high";
  reason?: string;
  elevated?: boolean;
  jevVerdict?: string;
  pluginTool?: boolean;
  /** Set once a button was pressed; the post is sent exactly once. */
  decision: ApprovalDecision | null;
  editedArgs?: Record<string, unknown>;
  rejectReason?: string;
  /**
   * The proposed patch an `apply_patch` call waits on, whole, so the card draws its diff without
   * another round trip (legacy `ApprovalCard.tsx:22-38`). Only `apply_patch` carries one.
   */
  patch?: Patch;
  /** The same patch's id, for a card keyed by it. */
  patchId?: string;
}

export type ApprovalDecision = "once" | "task" | "allowAllForTask" | "deny";

/** The decision of a patch review (legacy `decidePatch`). */
export type PatchDecision = "approve" | "reject";

/** A question as its card draws it: pending, or the compact line of one already answered here. */
export interface QuestionItem {
  taskId: string;
  questionId: string;
  question: ChatQuestion;
  agent: string;
  /** When it was asked, from the snapshot; the moment it arrived for a live one. */
  at: number;
  /** Set once answered here (legacy `QuestionItem.origin` and `answer`); the card shows the compact line. */
  answered?: { answer: Answer; origin: string };
}

/** The safeguard refusal a task is waiting on (`ada.chat.refusal`), with the user's chosen action once pressed. */
export interface PendingRefusal extends ChatRefusal {
  decision: "retry" | "cancel" | null;
  chosen?: RefusalAlternative;
}

export const PERMISSION_MODES = ["safety", "auto", "ask"] as const;

const drafts = signal<Record<string, Draft>>({});
const turning = signal<Record<string, boolean>>({});
/** Snapshot revision observed when the turn finished. A later revision is the persisted result. */
const doneAt = signal<Record<string, number | null>>({});
/** Live tool calls of the running turn, by task. Dropped when the turn settles into stored rows. */
const liveTools = signal<Record<string, ToolCard[]>>({});
/**
 * The id of the reply the running turn is writing, by task, announced before its first token. It is
 * the id the row keeps once stored, so the state of a form inside it survives the turn.
 */
const replyStarted = signal<Record<string, string>>({});
/** The one approval a task is waiting on. Kept per task so another task never shows it. */
const approvals = signal<Record<string, Approval | null>>({});
/** The safeguard refusal a task is waiting on (`ada.chat.refusal`), keyed by task id. */
const refusals = signal<Record<string, PendingRefusal | null>>({});
/** The patch decisions on their way, by patch id: the review locks its buttons until the answer. */
const patchDeciding = signal<Record<string, { taskId: string; decision: PatchDecision }>>({});
/** Questions announced by a running turn, by task, oldest first. */
const liveQuestions = signal<Record<string, TaskQuestion[]>>({});
/** Questions answered here, by task and question id: the card keeps their compact line. */
const answeredQuestions = signal<Record<string, Record<string, { item: TaskQuestion; answer: Answer; origin: string }>>>({});
const transcripts = signal<Record<string, ChatMessage[]>>({});
const eventLogs = signal<Record<string, TaskEventRow[]>>({});
const liveTurnContext = signal<Record<string, Partial<TaskContext>>>({});
/** Tasks whose steps are being generated (`ada.task.plan.generate`), by task id. */
const planGenerating = signal<Record<string, boolean>>({});
/** The last generation error of each task, shown next to the plan until the next attempt. */
const planErrors = signal<Record<string, string | null>>({});
const pendingPlanRequests = new Map<string, { taskId: string; timer: ReturnType<typeof setTimeout> }>();
const PLAN_GENERATE_TIMEOUT_MS = 120_000;
let planRequestSeq = 0;

export const chatError = signal<{ taskId: string; message: string } | null>(null);
export const composerSeed = signal("");
/** Per-task composer text. A missing key shows `composerSeed` (a failed send puts the text back). */
export const composerText = signal<Record<string, string>>({});

export type PendingAttachment = Omit<Attachment, "size"> & { size?: number };
export const composerAttachments = signal<Record<string, PendingAttachment[]>>({});
const pickingAttachments = signal<string | null>(null);

/**
 * A picture, sound or video of the project's media library held by the draft (legacy `MediaAsset`
 * attached to the message): the id names it, `path` is the file the host reads it from, and the
 * rest is what the legacy put in the note the model reads.
 */
export interface ComposerMedia {
  id: string;
  name: string;
  kind: string;
  mime: string;
  bytes: number;
  path: string;
}
export const composerMedia = signal<Record<string, ComposerMedia[]>>({});
/** The host's `file:` URL per `projectId:assetId`, asked through `media.url` for the draft's chips. */
export const composerMediaUrls = signal<Record<string, string>>({});
const askedPreviews = new Set<string>();

/** The URL of a draft's picture, or "" until the host answers. */
export function mediaUrlOf(projectId: string, assetId: string): string {
  return composerMediaUrls()[`${projectId}:${assetId}`] ?? "";
}

/** Adds the assets a generation produced to the draft, once each, and asks for their pictures. */
export function addMediaAssets(assets: ComposerMedia[]): void {
  const id = selectedTaskId();
  if (id === null || assets.length === 0) return;
  const held = composerMedia()[id] ?? [];
  const next = [...held];
  for (const asset of assets) if (!next.some((entry) => entry.id === asset.id)) next.push(asset);
  composerMedia.set({ ...composerMedia(), [id]: next });
  const projectId = currentProject()?.id ?? "";
  for (const asset of assets) {
    if (asset.kind !== "image") continue;
    const key = `${projectId}:${asset.id}`;
    if (askedPreviews.has(key)) continue;
    askedPreviews.add(key);
    try {
      host.post("media.url", { projectId, assetId: asset.id });
    } catch {
      askedPreviews.delete(key);
    }
  }
}

export function removeMedia(id: string, assetId: string): void {
  composerMedia.set({ ...composerMedia(), [id]: (composerMedia()[id] ?? []).filter((asset) => asset.id !== assetId) });
}

export function pickAttachments(): void {
  const id = selectedTaskId();
  if (id === null || pickingAttachments() !== null) return;
  pickingAttachments.set(id);
  try {
    host.post("ada.fs.pickFile", { multiple: true });
  } catch {
    pickingAttachments.set(null);
    chatError.set({ taskId: id, message: t("work.error") });
  }
}

export const LARGE_PASTE_THRESHOLD = 12_000;

export function saveLargePaste(taskId: string, text: string): void {
  if (taskId === "" || text.length < LARGE_PASTE_THRESHOLD) return;
  chatError.set(null);
  try {
    host.post("ada.task.attachment.save", { taskId, text });
  } catch {
    chatError.set({ taskId, message: t("work.error") });
  }
}

export function removeAttachment(id: string, path: string): void {
  composerAttachments.set({ ...composerAttachments(), [id]: (composerAttachments()[id] ?? []).filter((file) => file.path !== path) });
}

export const currentTask = computed(
  () => snapshot().tasks.find((task) => task.id === selectedTaskId()) ?? null,
);

export const currentProject = computed(() => {
  const task = currentTask();
  return snapshot().projects.find((project) => project.id === task?.projectId) ?? null;
});

export function isTurning(id: string): boolean {
  return turning()[id] === true || snapshot().tasks.find((task) => task.id === id)?.state === "running";
}

export function taskTurnContext(id: string): TaskContext | null {
  if (id === "") return null;
  const open = snapshot().openTask;
  const snapCtx = open?.id === id ? (open.context ?? null) : null;
  const live = liveTurnContext()[id];
  if (snapCtx === null && live === undefined) return null;
  const task = snapshot().tasks.find((row) => row.id === id);
  const providerMax = snapshot().providers.find((p) => p.id === task?.provider)?.contextTokens ?? undefined;
  return {
    tokensIn: live?.tokensIn ?? snapCtx?.tokensIn ?? 0,
    cacheTokens: live?.cacheTokens ?? snapCtx?.cacheTokens ?? 0,
    ...(snapCtx?.contextTokens !== undefined || live?.contextTokens !== undefined
      ? { contextTokens: live?.contextTokens ?? snapCtx?.contextTokens }
      : {}),
    ...(snapCtx?.maxContextTokens !== undefined || live?.maxContextTokens !== undefined || providerMax !== undefined
      ? { maxContextTokens: live?.maxContextTokens ?? snapCtx?.maxContextTokens ?? providerMax }
      : {}),
    ...(snapCtx?.compacting === true || live?.compacting === true ? { compacting: true } : {}),
  };
}

/** The tool call the running turn is on now: the newest live card still started, or null. */
export function activeTool(id: string): ToolCard | null {
  const cards = liveTools()[id] ?? [];
  for (let at = cards.length - 1; at >= 0; at -= 1) {
    const card = cards[at];
    if (card !== undefined && card.status === "started") return card;
  }
  return null;
}

/** What the composer of a task holds: its own draft, or the seed a failed send put back. */
export function composerDraft(id: string): string {
  const typed = composerText()[id];
  return typed === undefined ? composerSeed() : typed;
}

/** Events loaded by "Load older", by task: always older than the page the snapshot carries. */
const olderEvents = signal<Record<string, TaskEventRow[]>>({});
/** What the last `ada.task.history` said about the task, once it was asked. It wins over the snapshot's. */
const historyCursor = signal<Record<string, { hasOlder: boolean; firstEventId: number | null }>>({});
const historyLoading = signal<Record<string, boolean>>({});

/** Events by id, ascending, once each: a page may overlap the one already held. */
function mergeEvents(...lists: readonly TaskEventRow[][]): TaskEventRow[] {
  const byId = new Map<number, TaskEventRow>();
  for (const list of lists) for (const event of list) byId.set(event.id, event);
  return [...byId.values()].sort((a, b) => a.id - b.id);
}

export function eventsFor(id: string): TaskEventRow[] {
  const open = snapshot().openTask;
  const page = open?.id === id ? open.events : (eventLogs()[id] ?? []);
  const older = olderEvents()[id];
  return older === undefined || older.length === 0 ? page : mergeEvents(older, page);
}

/** Whether the task has events before the oldest one loaded. */
export function hasOlderEvents(id: string): boolean {
  const cursor = historyCursor()[id];
  if (cursor !== undefined) return cursor.hasOlder;
  const open = snapshot().openTask;
  return open?.id === id && open.hasOlder === true;
}

export function loadingOlder(id: string): boolean {
  return historyLoading()[id] === true;
}

/** Asks for the page before the oldest event held. One request at a time per task. */
export function loadOlder(id: string): void {
  if (!hasOlderEvents(id) || loadingOlder(id)) return;
  const open = snapshot().openTask;
  const cursor = historyCursor()[id];
  const beforeEvent = cursor !== undefined ? cursor.firstEventId : open?.id === id ? (open.firstEventId ?? null) : null;
  if (beforeEvent === null) return;
  historyLoading.set({ ...historyLoading(), [id]: true });
  try {
    host.post("ada.task.history", { taskId: id, beforeEvent });
  } catch {
    historyLoading.set({ ...historyLoading(), [id]: false });
    chatError.set({ taskId: id, message: t("work.error") });
  }
}

function applyHistory(data: Partial<TaskHistoryPage> & { error?: unknown } | undefined): void {
  if (typeof data?.taskId !== "string") return;
  const id = data.taskId;
  historyLoading.set({ ...historyLoading(), [id]: false });
  if (typeof data.error === "string" && data.error !== "") {
    chatError.set({ taskId: id, message: data.error });
    return;
  }
  if (!Array.isArray(data.events)) return;
  olderEvents.set({ ...olderEvents(), [id]: mergeEvents(olderEvents()[id] ?? [], data.events) });
  historyCursor.set({
    ...historyCursor(),
    [id]: { hasOlder: data.hasOlder === true, firstEventId: typeof data.firstEventId === "number" ? data.firstEventId : null },
  });
}

/** The newest orchestrator effort set on the task, else the project's, else the global setting. */
export function effortOf(task: Task | null): string {
  const own = task?.orchestratorEffort;
  if (typeof own === "string" && own !== "") return own;
  const project = task === null ? undefined : snapshot().projects.find((row) => row.id === task.projectId);
  const fromProject = project?.orchestratorEffort;
  if (typeof fromProject === "string" && fromProject !== "") return fromProject;
  return settingStr("orchestratorEffort");
}

/** Saves the task with only its orchestrator effort changed. The refreshed snapshot shows the result. */
export function setOrchestratorEffort(effort: string): void {
  const task = currentTask();
  if (task === null || isTurning(task.id) || task.orchestratorEffort === effort) return;
  try {
    host.post("ada.task.save", taskSaveBody(task, { orchestratorEffort: effort }));
  } catch {
    chatError.set({ taskId: task.id, message: t("work.error") });
  }
}

export function openError(id: string): string | null {
  const open = snapshot().openTask;
  return open?.id === id && open.error ? open.error : null;
}

function storedMessages(id: string): ChatMessage[] {
  const open = snapshot().openTask;
  if (open?.id === id) return open.messages;
  return transcripts()[id] ?? [];
}

function sameAttachments(left: PendingAttachment[] = [], right: PendingAttachment[] = []): boolean {
  return left.length === right.length && left.every((file, index) => file.path === right[index]?.path);
}

/** Persisted rows plus the in-flight user line and assistant text, without a second copy once saved. */
export const conversation = computed((): Row[] => {
  const id = selectedTaskId();
  if (id === null) return [];
  const live = liveTools()[id] ?? [];
  const liveById = new Map(live.map((card) => [card.callId, card]));
  const stored = new Set<string>();
  const rows: Row[] = [];
  for (const message of storedMessages(id)) {
    // An assistant row that only issued tool calls has no text; its calls show as cards.
    if (message.role === "assistant" && message.body === "" && message.evidenceCount > 0) continue;
    const row: Row = {
      id: message.id,
      taskId: id,
      role: message.role,
      body: message.body,
      createdAt: message.createdAt,
      evidenceCount: message.evidenceCount,
      draft: false,
      attachments: message.attachments,
      context: message.context,
    };
    if (message.role === "tool") {
      const callId = message.callId ?? "";
      const seen = liveById.get(callId);
      stored.add(callId);
      row.tool = {
        callId,
        name: seen?.name || message.tool || "",
        status: seen?.status ?? "",
        summary: seen?.summary ?? "",
      };
    }
    rows.push(row);
  }
  // A live card whose result is already stored was merged into that row above.
  for (const card of live) {
    if (stored.has(card.callId)) continue;
    rows.push({
      id: `draft-tool:${card.callId}`,
      taskId: id,
      role: "tool",
      body: "",
      createdAt: null,
      evidenceCount: 0,
      draft: true,
      tool: card,
    });
  }
  const draft = drafts()[id];
  if (draft === undefined) return rows;
  const lastUser = [...rows].reverse().find((row) => row.role === "user");
  if (draft.user !== "" && !(lastUser?.body === draft.user && sameAttachments(lastUser.attachments, draft.attachments))) {
    rows.push({
      id: `draft-user:${id}`,
      taskId: id,
      attachments: draft.attachments,
      role: "user",
      body: draft.user,
      createdAt: null,
      evidenceCount: 0,
      draft: true,
    });
  }
  const last = rows.at(-1);
  const streaming = draft.assistant !== "" || turning()[id] === true;
  const announced = replyStarted()[id] ?? null;
  // Never two rows with one id: once the reply lands, the stored row carries it.
  const already = announced !== null && rows.some((row) => row.id === announced);
  if (streaming && !already && !(last?.role === "assistant" && last.body === draft.assistant && !last.draft)) {
    rows.push({
      // The id the row will keep: announced by `ada.chat.started` before the first token.
      id: announced ?? `draft-assistant:${id}`,
      taskId: id,
      role: "assistant",
      body: draft.assistant,
      createdAt: null,
      evidenceCount: 0,
      draft: true,
    });
  }
  return rows;
});

/**
 * Sends a turn. `display` is the line the conversation shows when it differs from what the model
 * reads (legacy `sendMessage(taskId, message, { display })`): a form's button sends the composed
 * text to the model and the button's own words to the person. The draft's attachments and media
 * ride along: the files by path, and every library asset named by id in the note the model reads,
 * as the legacy's `SendMedia` did.
 */
export function sendChat(taskId: string, text: string, display?: string): void {
  const alreadyTurning = isTurning(taskId);
  const clean = text.trim();
  const files = composerAttachments()[taskId] ?? [];
  const media = composerMedia()[taskId] ?? [];
  const note = media
    .map((asset) => `[Attached ${asset.kind}: ${asset.name} (${asset.bytes} bytes, ${asset.mime}). The project's media library holds it as ${asset.id}.]`)
    .join("\n");
  const body = [clean, note].filter((part) => part !== "").join("\n\n");
  if (body === "" && files.length === 0) return;
  const paths = [...new Set([...files.map((file) => file.path), ...media.map((asset) => asset.path)])];
  const held: PendingAttachment[] = [
    ...files,
    ...media.map((asset) => ({ path: asset.path, name: asset.name, size: asset.bytes })),
  ];
  chatError.set(null);
  composerSeed.set("");
  // The shell trims what it shows, so the row compared against the stored one is trimmed too; a
  // display that trims to nothing is no display, and the line is the text itself.
  const fallback = () => t("chat.attachedFiles").replace("{count}", String(held.length));
  // The legacy shows at most 2000 characters of the draft; the host refuses a longer display.
  const shown = (display ?? clean).trim().slice(0, 2000) || (held.length ? fallback() : clean);
  const priorAssistant = alreadyTurning ? (drafts()[taskId]?.assistant ?? "") : "";
  drafts.set({ ...drafts(), [taskId]: { user: shown, assistant: priorAssistant, attachments: held } });
  if (!alreadyTurning) {
    // Until this turn's reply is announced, its row is named by the task alone.
    const started = { ...replyStarted() };
    delete started[taskId];
    replyStarted.set(started);
    setLive(taskId, []);
    setApproval(taskId, null);
    setRefusal(taskId, null);
  }
  turning.set({ ...turning(), [taskId]: true });
  doneAt.set({ ...doneAt(), [taskId]: null });
  try {
    host.post("ada.chat.send", {
      taskId,
      text: body,
      ...(shown === body ? {} : { display: shown }),
      ...(paths.length ? { attachments: paths } : {}),
    });
    composerAttachments.set({ ...composerAttachments(), [taskId]: [] });
    composerMedia.set({ ...composerMedia(), [taskId]: [] });
  } catch {
    if (!alreadyTurning) turning.set({ ...turning(), [taskId]: false });
    chatError.set({ taskId, message: t("work.error") });
  }
}

export const ENDED_STATES = ["cancelled", "failed", "interrupted", "done"] as const;

export function canContinue(state: string): boolean {
  return state === "stopped" || (ENDED_STATES as readonly string[]).includes(state);
}

export function continueTurn(taskId: string): void {
  if (taskId === "" || isTurning(taskId)) return;
  chatError.set(null);
  const started = { ...replyStarted() };
  delete started[taskId];
  replyStarted.set(started);
  setLive(taskId, []);
  setApproval(taskId, null);
  setRefusal(taskId, null);
  turning.set({ ...turning(), [taskId]: true });
  doneAt.set({ ...doneAt(), [taskId]: null });
  try {
    host.post("ada.chat.continue", { taskId });
  } catch {
    turning.set({ ...turning(), [taskId]: false });
    chatError.set({ taskId, message: t("work.error") });
  }
}

export function closeTask(taskId: string): void {
  if (taskId === "") return;
  try {
    host.post("ada.task.close", { taskId });
  } catch {
    chatError.set({ taskId, message: t("work.error") });
  }
}

/** Whether the task's steps are being generated by the shell right now. */
export function isGeneratingPlan(taskId: string): boolean {
  return planGenerating()[taskId] === true;
}

/** The shell's last step-generation error for the task, if any. */
export function planGenerateError(taskId: string): string | null {
  return planErrors()[taskId] ?? null;
}

function setPlanGenerating(taskId: string, busy: boolean): void {
  const next = { ...planGenerating() };
  if (busy) next[taskId] = true;
  else delete next[taskId];
  planGenerating.set(next);
}

function setPlanError(taskId: string, message: string | null): void {
  const next = { ...planErrors() };
  if (message === null) delete next[taskId];
  else next[taskId] = message;
  planErrors.set(next);
}

/**
 * Asks the shell to build the task's plan (`ada.task.plan.generate`): it seeds from the Spec or asks
 * the model, stores a sectioned `todos` event and answers; the view reloads the task on success.
 */
export function generateTaskPlan(taskId: string): void {
  if (taskId === "" || isGeneratingPlan(taskId)) return;
  const requestId = `plan-generate-${++planRequestSeq}`;
  setPlanGenerating(taskId, true);
  setPlanError(taskId, null);
  const timer = setTimeout(() => {
    const pending = pendingPlanRequests.get(requestId);
    if (pending === undefined) return;
    pendingPlanRequests.delete(requestId);
    setPlanGenerating(pending.taskId, false);
    setPlanError(pending.taskId, t("task.planGenerateError"));
  }, PLAN_GENERATE_TIMEOUT_MS);
  pendingPlanRequests.set(requestId, { taskId, timer });
  try {
    host.post("ada.task.plan.generate", { requestId, taskId });
  } catch {
    clearTimeout(timer);
    pendingPlanRequests.delete(requestId);
    setPlanGenerating(taskId, false);
    setPlanError(taskId, t("task.planGenerateError"));
  }
}

function applyPlanGenerate(data: TaskPlanGenerateReply | undefined): void {
  const requestId = typeof data?.requestId === "string" ? data.requestId : "";
  const pending = requestId === "" ? undefined : pendingPlanRequests.get(requestId);
  if (pending !== undefined) {
    clearTimeout(pending.timer);
    pendingPlanRequests.delete(requestId);
  }
  const taskId = typeof data?.taskId === "string" && data.taskId !== "" ? data.taskId : (pending?.taskId ?? "");
  if (taskId === "") return;
  setPlanGenerating(taskId, false);
  const error = typeof data?.error === "string" ? data.error.trim() : "";
  if (data?.ok === true && error === "") {
    setPlanError(taskId, null);
    try {
      host.post("ada.task.open", { taskId });
    } catch {
      setPlanError(taskId, t("task.planGenerateError"));
    }
    return;
  }
  setPlanError(taskId, error === "" ? t("task.planGenerateError") : error);
}

function setLive(taskId: string, cards: ToolCard[]): void {
  if (cards.length === 0 && liveTools()[taskId] === undefined) return;
  const next = { ...liveTools() };
  if (cards.length === 0) delete next[taskId];
  else next[taskId] = cards;
  liveTools.set(next);
}

function setApproval(taskId: string, approval: Approval | null): void {
  if ((approvals()[taskId] ?? null) === approval) return;
  approvals.set({ ...approvals(), [taskId]: approval });
}

function setRefusal(taskId: string, refusal: PendingRefusal | null): void {
  if ((refusals()[taskId] ?? null) === refusal) return;
  refusals.set({ ...refusals(), [taskId]: refusal });
}

/** The safeguard refusal the selected task is waiting on, or null. */
export function pendingRefusal(): PendingRefusal | null {
  const id = selectedTaskId();
  return id === null ? null : (refusals()[id] ?? null);
}

/** Posts the user's choice after a safeguard refusal (`ada.chat.refusal.answer`). */
export function answerRefusal(action: "retry" | "cancel", alternative?: RefusalAlternative): void {
  const taskId = selectedTaskId();
  const refusal = pendingRefusal();
  if (taskId === null || refusal === null || refusal.decision !== null) return;
  if (action === "retry" && alternative === undefined) return;
  setRefusal(taskId, {
    ...refusal,
    decision: action,
    ...(alternative === undefined ? {} : { chosen: alternative }),
  });
  try {
    host.post("ada.chat.refusal.answer", {
      taskId,
      callId: refusal.callId,
      action,
      ...(alternative === undefined ? {} : { runtime: alternative.runtime, model: alternative.model }),
    });
  } catch {
    setRefusal(taskId, refusal);
    chatError.set({ taskId, message: t("work.error") });
  }
}

/** Every task waiting on a tool approval that has not been decided yet. */
export const pendingApprovals = computed((): { taskId: string; approval: Approval }[] => {
  const out: { taskId: string; approval: Approval }[] = [];
  for (const [taskId, approval] of Object.entries(approvals())) {
    if (approval !== null && approval.decision === null) out.push({ taskId, approval });
  }
  return out;
});

/** The approval the selected task is waiting on, or null. Never another task's. */
export function pendingApproval(): Approval | null {
  const id = selectedTaskId();
  return id === null ? null : (approvals()[id] ?? null);
}

/** Posts the decision once; a second press, or a press after the choice, does nothing. */
export function resolveApproval(
  decision: ApprovalDecision,
  options?: { args?: Record<string, unknown>; reason?: string },
): void {
  const taskId = selectedTaskId();
  const approval = pendingApproval();
  if (taskId === null || approval === null || approval.decision !== null) return;
  const cleanReason = options?.reason?.trim();
  setApproval(taskId, {
    ...approval,
    decision,
    ...(options?.args !== undefined ? { editedArgs: options.args } : {}),
    ...(cleanReason !== undefined && cleanReason !== "" ? { rejectReason: cleanReason } : {}),
  });
  try {
    host.post("ada.chat.approval.resolve", {
      taskId,
      callId: approval.callId,
      decision,
      argsHash: approval.argsHash,
      ...(options?.args !== undefined ? { args: options.args } : {}),
      ...(cleanReason !== undefined && cleanReason !== "" ? { reason: cleanReason } : {}),
    });
  } catch {
    setApproval(taskId, approval);
    chatError.set({ taskId, message: t("work.error") });
  }
}

/** The decision of a patch review on its way, or null while it can be pressed. */
export function patchDecisionOf(id: string): PatchDecision | null {
  return patchDeciding()[id]?.decision ?? null;
}

/** Forgets the decisions of a task, so its reviews can be pressed again (a refused post, or the answer). */
function clearPatchDeciding(taskId: string): void {
  const kept = Object.entries(patchDeciding()).filter(([, row]) => row.taskId !== taskId);
  if (kept.length === Object.keys(patchDeciding()).length) return;
  patchDeciding.set(Object.fromEntries(kept));
}

/**
 * Posts the approve or reject of a patch once (legacy `decidePatch`, `core.ts:986-995`): the post is
 * `ada.chat.patch.decide` and the shell answers on `ada.chat.patch` with the patch or its error. With
 * no turn waiting on it, the shell applies or rejects an orphan patch by hand.
 */
export function decidePatch(patch: Patch, decision: PatchDecision): void {
  if (patchDecisionOf(patch.id) !== null) return;
  patchDeciding.set({ ...patchDeciding(), [patch.id]: { taskId: patch.taskId, decision } });
  try {
    host.post("ada.chat.patch.decide", { taskId: patch.taskId, patchId: patch.id, decision });
  } catch {
    clearPatchDeciding(patch.taskId);
    chatError.set({ taskId: patch.taskId, message: t("work.error") });
  }
}

/**
 * The proposed patches of the open task that no waiting turn carries, oldest first: the agent never
 * applied one, or the app restarted, so the person decides it by hand (legacy `TaskView.tsx:261`,
 * shown at `:625-627`). While the task runs or waits, its patch is the card of the turn itself.
 */
export function orphanPatches(): Patch[] {
  const id = selectedTaskId();
  const open = snapshot().openTask;
  if (id === null || open === null || open.id !== id) return [];
  const task = snapshot().tasks.find((row) => row.id === id);
  if (task !== undefined && (task.state === "running" || task.state === "pending")) return [];
  if (isTurning(id)) return [];
  const approval = pendingApproval();
  const waiting = approval?.patch?.id ?? approval?.patchId ?? "";
  return (open.patches ?? []).filter((patch) =>
    patch.state === "proposed" && patch.id !== waiting
  );
}

/** The states a patch may have on the wire, and what one file of it may be (`PatchState`, `PatchStatus`). */
const PATCH_STATES: readonly PatchState[] = ["proposed", "approved", "rejected", "applied", "conflict"];
const PATCH_STATUSES: readonly PatchFile["status"][] = ["added", "modified", "deleted"];

/**
 * A patch out of a host event, when it has the shape the store promises (legacy `PatchView`); null
 * otherwise, so a malformed event never draws a review with invented fields.
 */
function asPatch(value: unknown): Patch | null {
  if (typeof value !== "object" || value === null) return null;
  const row = value as Record<string, unknown>;
  const id = typeof row.id === "string" ? row.id : "";
  const taskId = typeof row.taskId === "string" ? row.taskId : "";
  const stepId = typeof row.stepId === "string" ? row.stepId : "";
  const state = PATCH_STATES.find((one) => one === row.state);
  const diff = typeof row.diff === "string" ? row.diff : "";
  if (id === "" || taskId === "" || stepId === "" || state === undefined || diff.trim() === "") return null;
  if (!Array.isArray(row.files) || row.files.length === 0) return null;
  const files: PatchFile[] = [];
  for (const file of row.files) {
    if (typeof file !== "object" || file === null) return null;
    const one = file as Record<string, unknown>;
    const status = PATCH_STATUSES.find((known) => known === one.status);
    const path = typeof one.path === "string" ? one.path : "";
    const added = typeof one.added === "number" && Number.isFinite(one.added) ? one.added : null;
    const removed = typeof one.removed === "number" && Number.isFinite(one.removed) ? one.removed : null;
    if (status === undefined || path === "" || added === null || removed === null) return null;
    files.push({ path, status, added, removed });
  }
  const conflicts = Array.isArray(row.conflicts)
    ? row.conflicts.filter((one): one is string => typeof one === "string")
    : [];
  const createdAt = typeof row.createdAt === "number" && Number.isFinite(row.createdAt) ? row.createdAt : 0;
  return { id, taskId, stepId, state, files, diff, conflicts, createdAt };
}

const QUESTION_KINDS = ["choice", "yesno", "number", "text"] as const;

/** An answer of the shapes `AnswerSchema` allows, or null: text of at most 4000 characters, a finite number, a boolean. */
function asAnswer(value: unknown): Answer | null {
  if (typeof value === "string") return value.length <= 4000 ? value : null;
  if (typeof value === "boolean") return value;
  if (typeof value === "number" && Number.isFinite(value)) return value;
  return null;
}

/**
 * A question out of a host event, when it has the shape `QuestionSchema` promises (prompt and reason
 * non-empty, a known kind, a default that fits the kind, choices for a choice); null otherwise, so a
 * malformed event never draws a card with invented fields.
 */
function asQuestion(value: unknown): ChatQuestion | null {
  if (typeof value !== "object" || value === null) return null;
  const row = value as Record<string, unknown>;
  const prompt = typeof row.prompt === "string" ? row.prompt.trim() : "";
  const reason = typeof row.reason === "string" ? row.reason.trim() : "";
  const kind = QUESTION_KINDS.find((one) => one === row.kind);
  const fallback = asAnswer(row.default);
  if (prompt === "" || reason === "" || kind === undefined || fallback === null) return null;
  const choices = Array.isArray(row.choices)
    ? row.choices.filter((one): one is string => typeof one === "string" && one.trim() !== "")
    : undefined;
  if (kind === "choice" && (choices === undefined || choices.length < 2 || !choices.includes(String(fallback)))) return null;
  if (kind === "yesno" && typeof fallback !== "boolean") return null;
  if (kind === "number" && typeof fallback !== "number") return null;
  if (kind === "text" && typeof fallback !== "string") return null;
  return { prompt, reason, kind, ...(choices === undefined ? {} : { choices }), default: fallback };
}

/** The compact line of a question answered here, or nothing while it waits. */
function answeredLine(record: { answer: Answer; origin: string } | undefined): { answered?: { answer: Answer; origin: string } } {
  return record === undefined ? {} : { answered: { answer: record.answer, origin: record.origin } };
}

/**
 * The questions of a task, oldest first: the pending ones the snapshot carries, the ones a running
 * turn announced, and those already answered here, which keep their compact line.
 */
export function questionItems(id: string, task = snapshot().tasks.find((row) => row.id === id)): QuestionItem[] {
  // The snapshot's rows have no task id: the card is shown inside its task, so it is stamped here.
  const pending: TaskQuestion[] = (task?.questions ?? []).map((row) => ({ ...row, taskId: id }));
  for (const question of liveQuestions()[id] ?? []) {
    if (!pending.some((one) => one.questionId === question.questionId)) pending.push(question);
  }
  const answered = answeredQuestions()[id] ?? {};
  const items: QuestionItem[] = pending.map((question) => ({
    ...question,
    at: question.at ?? 0,
    ...answeredLine(answered[question.questionId]),
  }));
  for (const [questionId, record] of Object.entries(answered)) {
    if (items.some((one) => one.questionId === questionId)) continue;
    items.push({ ...record.item, at: record.item.at ?? 0, ...answeredLine(record) });
  }
  return items.sort((left, right) => left.at - right.at);
}

/**
 * Posts the answer once. A post the host refuses throws here, so the card keeps the question and
 * shows what went wrong; a question answered is kept for its compact line, with origin `user`.
 */
export function answerQuestion(item: QuestionItem, answer: Answer): void {
  host.post("ada.chat.question.answer", { taskId: item.taskId, questionId: item.questionId, answer });
  const task = { ...(answeredQuestions()[item.taskId] ?? {}) };
  task[item.questionId] = {
    item: { taskId: item.taskId, questionId: item.questionId, question: item.question, agent: item.agent, at: item.at },
    answer,
    origin: "user",
  };
  answeredQuestions.set({ ...answeredQuestions(), [item.taskId]: task });
}

/** Forgets the questions a finished turn announced: they were settled with their default. */
function clearLiveQuestions(taskId: string): void {
  if (liveQuestions()[taskId] === undefined) return;
  const next = { ...liveQuestions() };
  delete next[taskId];
  liveQuestions.set(next);
}

/**
 * Drops the compact line of every answer the task still lists as pending: the host refused it (no
 * longer waiting), so the question is open again. `id` of "" covers a post the host could not parse.
 */
function revertAnswers(taskId: string): void {
  const answered = answeredQuestions();
  const next = { ...answered };
  let changed = false;
  for (const id of taskId === "" ? Object.keys(answered) : [taskId]) {
    const records = answered[id];
    if (records === undefined) continue;
    const pending = new Set((snapshot().tasks.find((task) => task.id === id)?.questions ?? []).map((one) => one.questionId));
    const kept = Object.fromEntries(Object.entries(records).filter(([questionId]) => !pending.has(questionId)));
    if (Object.keys(kept).length === Object.keys(records).length) continue;
    changed = true;
    if (Object.keys(kept).length === 0) delete next[id];
    else next[id] = kept;
  }
  if (changed) answeredQuestions.set(next);
}

/** The body of `ada.task.save` with every stored field kept; `change` replaces or adds the ones being edited. */
export function taskSaveBody(task: Task, change: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    id: task.id,
    title: task.title,
    provider: task.ownProvider === "" ? null : task.ownProvider,
    model: task.ownModel,
    permissionMode: task.permissionMode,
    inWork: task.inWork,
    pinned: task.pinned,
    archived: task.archived,
    // Kept on every save: without it the shell could read an absent field as "inherit".
    ...(typeof task.orchestratorEffort === "string" ? { orchestratorEffort: task.orchestratorEffort } : {}),
    ...change,
  };
}

/**
 * Saves the task with only its permission mode changed. The picker confirms Auto before calling
 * this with `confirmAuto` true; `confirmAuto` is never sent on a normal save or an Ask choice.
 */
export function setPermissionMode(mode: string, confirmAuto = false): void {
  const task = currentTask();
  if (task === null) return;
  const target = mode === "auto" ? "auto" : "safety";
  if (task.permissionMode === target) return;
  if (target === "auto" && !confirmAuto) return;
  try {
    host.post("ada.task.save", taskSaveBody(task, { permissionMode: target, ...(target === "auto" && confirmAuto ? { confirmAuto: true } : {}) }));
  } catch {
    chatError.set({ taskId: task.id, message: t("work.error") });
  }
}

export function cancelChat(taskId: string): void {
  setApproval(taskId, null);
  setRefusal(taskId, null);
  // The turn settles every question it waits on with its default and origin `stopped`.
  clearLiveQuestions(taskId);
  try {
    host.post("ada.chat.cancel", { taskId });
  } catch {
    chatError.set({ taskId, message: t("work.error") });
  }
}

export function clearComposer(taskId: string): void {
  if (composerText()[taskId] === undefined) return;
  const next = { ...composerText() };
  delete next[taskId];
  composerText.set(next);
}

let composerSend: (() => void) | null = null;

export function registerComposerSend(send: (() => void) | null): void {
  composerSend = send;
}

let scrollNode: { scrollToEnd(options?: { animated?: boolean }): void; scrollTo?(options: { x?: number; y?: number; animated?: boolean }): void } | null = null;
let arm = false;
let followId: string | null = null;
let lastOffset: number | null = null;
const TRANSCRIPT_FOLLOW_GAP = 96;
let lastScrollGap = 0;
let scrollContentHeight = 0;
let viewportHeight = 0;
let settleTimers: ReturnType<typeof setTimeout>[] = [];
let userScrolled = false;
let contentEnd = 0;
export const transcriptScroll = {
  transcriptTail: signal(0),
  scrollTop: signal(0),
  viewport: signal(0),
};

// The last native scroll report tells us whether the reader was following before the layout grew.
const canFollowTranscript = (firstReport = false): boolean =>
  settingBool("autoFollowStreaming") && screen() === "task" && arm && !userScrolled &&
  (firstReport || lastScrollGap <= TRANSCRIPT_FOLLOW_GAP);

export const isFollowingTranscript = (): boolean => canFollowTranscript();

/** Extend the native range by the part it missed. Insets are separate from the reported content size. */
function updateTranscriptTail(): void {
  transcriptScroll.transcriptTail.set(viewportHeight > 0 ? Math.max(0, contentEnd - scrollContentHeight) : 0);
}

/** Records the scroll container's viewport height from layout before the first scroll event fires. */
export function noteTranscriptViewport(height: number): void {
  if (!Number.isFinite(height) || height <= 0) return;
  viewportHeight = height;
  if (transcriptScroll.viewport() !== height) transcriptScroll.viewport.set(height);
  updateTranscriptTail();
  if (canFollowTranscript()) jumpToEnd();
}

/** Shifts the scroll offset when content above the visible window grows while reading older history. */
export function shiftTranscriptScroll(delta: number): void {
  if (scrollNode === null || !Number.isFinite(delta) || Math.abs(delta) < 0.5 || canFollowTranscript()) return;
  const current = lastOffset ?? transcriptScroll.scrollTop();
  const nextY = Math.max(0, current + delta);
  lastOffset = nextY;
  transcriptScroll.scrollTop.set(nextY);
  try {
    scrollNode.scrollTo?.({ y: nextY, animated: false });
  } catch {
    // The transcript is not on screen yet.
  }
}

/** The end of the laid-out transcript, including its footer and padding. */
export function noteTranscriptContent(height: number): void {
  if (height === contentEnd) return;
  contentEnd = height;
  updateTranscriptTail();
  if (canFollowTranscript()) jumpToEnd();
}

export function bindTranscriptScroll(node: { scrollToEnd(options?: { animated?: boolean }): void; scrollTo?(options: { x?: number; y?: number; animated?: boolean }): void } | null): void {
  scrollNode = node;
  lastOffset = null;
  lastScrollGap = 0;
  scrollContentHeight = 0;
  viewportHeight = 0;
  contentEnd = 0;
  userScrolled = false;
  transcriptScroll.scrollTop.set(0);
  transcriptScroll.viewport.set(0);
  updateTranscriptTail();
  // The scroll view may be made after the effect that follows the newest entry has run (the shell
  // lays its panels out first).
  if (node !== null && canFollowTranscript()) jumpToEnd();
}

/** Record the starting offset to distinguish movement towards and away from the end. */
export function noteTranscriptDrag(offset: number): void {
  if (lastOffset !== null) lastOffset = offset;
}

export function noteTranscriptScroll(event: {
  offset: { y: number };
  contentSize: { height: number };
  size: { height: number };
}): void {
  const previousOffset = lastOffset;
  const firstReport = previousOffset === null;
  const previousTail = transcriptScroll.transcriptTail();
  scrollContentHeight = event.contentSize.height;
  viewportHeight = event.size.height;
  lastScrollGap = scrollContentHeight - viewportHeight - event.offset.y;
  if (lastScrollGap <= TRANSCRIPT_FOLLOW_GAP) userScrolled = false;
  else if (previousOffset !== null && event.offset.y < previousOffset - 0.5) userScrolled = true;
  lastOffset = event.offset.y;
  if (transcriptScroll.scrollTop() !== event.offset.y) transcriptScroll.scrollTop.set(event.offset.y);
  if (transcriptScroll.viewport() !== event.size.height) transcriptScroll.viewport.set(event.size.height);
  updateTranscriptTail();
  if ((firstReport || transcriptScroll.transcriptTail() > previousTail) && canFollowTranscript(firstReport)) {
    jumpToEnd();
  }
}

/**
 * Follow the newest entry. The first jump lands before the rows' fonts and media are laid out, so
 * it repeats over the first frames; the newest jump replaces the pending repeats, which keeps a
 * stream to one at a time instead of one per token.
 */
function jumpToEnd(): void {
  if (scrollNode === null) return;
  const toEnd = (): void => {
    if (scrollNode === null) return;
    try {
      if (viewportHeight > 0 && transcriptScroll.transcriptTail() > 0 && scrollNode.scrollTo !== undefined) {
        scrollNode.scrollTo({ y: contentEnd - viewportHeight, animated: false });
      } else {
        scrollNode.scrollToEnd({ animated: false });
      }
    } catch {
      // The transcript is not on screen yet.
    }
  };
  toEnd();
  for (const timer of settleTimers) clearTimeout(timer);
  settleTimers = [120, 400, 900, 1500].map((delay) => setTimeout(() => {
    if (canFollowTranscript()) toEnd();
  }, delay));
}

function rememberOpen(): void {
  const open = snapshot().openTask;
  if (open === null || open === undefined) return;
  transcripts.set({ ...transcripts(), [open.id]: open.messages });
  // The page the snapshot carries slides forward as the task grows. What it leaves behind joins the
  // older events when some were loaded, so the log never opens a gap between the two.
  const loaded = olderEvents()[open.id];
  const previous = eventLogs()[open.id];
  const start = open.events[0]?.id;
  if (loaded !== undefined && previous !== undefined && start !== undefined) {
    const left = previous.filter((event) => event.id < start);
    if (left.length > 0) olderEvents.set({ ...olderEvents(), [open.id]: mergeEvents(loaded, left) });
  }
  eventLogs.set({ ...eventLogs(), [open.id]: open.events });
  if (open.refusal != null) {
    const current = refusals()[open.id];
    if (current == null || current.callId !== open.refusal.callId) {
      setRefusal(open.id, { ...open.refusal, decision: null });
    }
  }
}

function settleDrafts(): void {
  const revision = snapshot().revision;
  const open = snapshot().openTask;
  const nextDrafts = { ...drafts() };
  const nextTurning = { ...turning() };
  let draftsChanged = false;
  let turningChanged = false;
  for (const id of Object.keys(nextDrafts)) {
    const task = snapshot().tasks.find((row) => row.id === id);
    const mark = doneAt()[id];
    const caughtUp = typeof mark === "number" && revision > mark;
    if (nextTurning[id] === true && caughtUp && task !== undefined && task.state !== "running") {
      nextTurning[id] = false;
      turningChanged = true;
    }
    if (nextTurning[id] === true) continue;
    const messages = open?.id === id ? open.messages : (transcripts()[id] ?? []);
    const draft = nextDrafts[id];
    if (draft === undefined) continue;
    const userSaved = messages.some((message) => message.role === "user" && message.body === draft.user && sameAttachments(message.attachments, draft.attachments));
    const assistantSaved =
      draft.assistant === "" ||
      messages.some((message) => message.role === "assistant" && message.body === draft.assistant);
    if (!userSaved && draft.user !== "" && open?.id === id && caughtUp) {
      composerSeed.set(draft.user);
      composerAttachments.set({ ...composerAttachments(), [id]: draft.attachments ?? [] });
      delete nextDrafts[id];
      draftsChanged = true;
      setLive(id, []);
    } else if (userSaved && assistantSaved && caughtUp) {
      delete nextDrafts[id];
      draftsChanged = true;
      setLive(id, []);
    }
  }
  if (draftsChanged) drafts.set(nextDrafts);
  if (turningChanged) turning.set(nextTurning);
}

/** Host events for one task's stream, and the keys the task screen adds. Call once from the root. */
export function connectChat(): void {
  host.on<{ action?: unknown; paths?: unknown; files?: Attachment[]; cancelled?: boolean; error?: string }>("ada.fs.picked", (data) => {
    const id = pickingAttachments();
    if (id === null || data?.action !== "ada.fs.pickFile") return;
    pickingAttachments.set(null);
    if (data.cancelled) return;
    if (data.error) {
      chatError.set({ taskId: id, message: data.error });
      return;
    }
    const picked = Array.isArray(data.files) ? data.files : Array.isArray(data.paths) ? data.paths.map((path) => ({ path })) : [];
    const files = new Map((composerAttachments()[id] ?? []).map((file) => [file.path, file]));
    for (const metadata of picked) {
      const path = metadata?.path;
      if (typeof path !== "string" || !path.startsWith("/")) continue;
      files.set(path, { path, name: "name" in metadata && typeof metadata.name === "string" && metadata.name !== "" ? metadata.name : path.split("/").at(-1) ?? path,
        ...("size" in metadata && typeof metadata.size === "number" && Number.isFinite(metadata.size) && metadata.size >= 0 ? { size: metadata.size } : { size: files.get(path)?.size }) });
    }
    composerAttachments.set({ ...composerAttachments(), [id]: [...files.values()] });
  });
  host.on<{ taskId?: unknown; ok?: unknown; file?: Attachment; error?: unknown }>("ada.task.attachment.save", (data) => {
    const id = typeof data?.taskId === "string" && data.taskId !== "" ? data.taskId : (selectedTaskId() ?? "");
    if (data?.ok !== true) {
      const message = typeof data?.error === "string" && data.error !== "" ? data.error : t("work.error");
      chatError.set({ taskId: id, message });
      return;
    }
    const file = data.file;
    if (id === "" || !file || typeof file.path !== "string" || file.path === "") return;
    const files = new Map((composerAttachments()[id] ?? []).map((entry) => [entry.path, entry]));
    files.set(file.path, {
      path: file.path,
      name: typeof file.name === "string" && file.name !== "" ? file.name : (file.path.split("/").at(-1) ?? file.path),
      ...(typeof file.size === "number" && Number.isFinite(file.size) && file.size >= 0 ? { size: file.size } : {}),
    });
    composerAttachments.set({ ...composerAttachments(), [id]: [...files.values()] });
  });
  // The draft's pictures: `media.url` answers with the host's `file:` URL for the chip.
  host.on<{ ok?: unknown; projectId?: unknown; id?: unknown; url?: unknown }>("media.url", (data) => {
    if (data === null || data.ok === false) return;
    if (typeof data.id !== "string" || typeof data.url !== "string") return;
    const projectId = typeof data.projectId === "string" ? data.projectId : (currentProject()?.id ?? "");
    const key = `${projectId}:${data.id}`;
    if (!askedPreviews.has(key)) return;
    composerMediaUrls.set({ ...composerMediaUrls(), [key]: data.url });
  });
  host.on<{ taskId?: unknown; messageId?: unknown; maxContextTokens?: unknown; contextTokens?: unknown; compacting?: unknown }>("ada.chat.started", (data) => {
    if (typeof data?.taskId !== "string" || typeof data.messageId !== "string" || data.messageId === "") return;
    replyStarted.set({ ...replyStarted(), [data.taskId]: data.messageId });
    const ctxPatch: Partial<TaskContext> = {};
    if (typeof data.maxContextTokens === "number" && Number.isFinite(data.maxContextTokens)) ctxPatch.maxContextTokens = data.maxContextTokens;
    if (typeof data.contextTokens === "number" && Number.isFinite(data.contextTokens)) ctxPatch.contextTokens = data.contextTokens;
    if (typeof data.compacting === "boolean") ctxPatch.compacting = data.compacting;
    if (Object.keys(ctxPatch).length > 0) {
      liveTurnContext.set({ ...liveTurnContext(), [data.taskId]: { ...liveTurnContext()[data.taskId], ...ctxPatch } });
    }
  });
  host.on<{ taskId?: unknown }>("ada.chat.step", (data) => {
    if (typeof data?.taskId !== "string" || data.taskId === "") return;
    const current = drafts()[data.taskId];
    if (current === undefined || current.assistant === "") return;
    drafts.set({ ...drafts(), [data.taskId]: { ...current, assistant: "" } });
  });
  host.on<{ taskId?: unknown; text?: unknown }>("ada.chat.delta", (data) => {
    if (typeof data?.taskId !== "string" || typeof data.text !== "string" || data.text === "") return;
    const current = drafts()[data.taskId] ?? { user: "", assistant: "" };
    drafts.set({ ...drafts(), [data.taskId]: { ...current, assistant: current.assistant + data.text } });
    if (turning()[data.taskId] !== true) turning.set({ ...turning(), [data.taskId]: true });
  });
  host.on<{ taskId?: unknown }>("ada.chat.done", (data) => {
    if (typeof data?.taskId !== "string") return;
    doneAt.set({ ...doneAt(), [data.taskId]: snapshot().revision });
    setApproval(data.taskId, null);
    setRefusal(data.taskId, null);
    clearLiveQuestions(data.taskId);
  });
  host.on<{ taskId?: unknown; tool?: unknown; callId?: unknown; status?: unknown; summary?: unknown }>(
    "ada.chat.tool",
    (data) => {
      if (typeof data?.taskId !== "string" || typeof data.callId !== "string") return;
      if (data.status !== "started" && data.status !== "finished" && data.status !== "denied") return;
      const cards = liveTools()[data.taskId] ?? [];
      const prior = cards.find((card) => card.callId === data.callId);
      const card: ToolCard = {
        callId: data.callId,
        name: typeof data.tool === "string" ? data.tool : (prior?.name ?? ""),
        status: data.status,
        summary: typeof data.summary === "string" ? data.summary : (prior?.summary ?? ""),
      };
      setLive(data.taskId, prior === undefined ? [...cards, card] : cards.map((c) => (c === prior ? card : c)));
      const waiting = approvals()[data.taskId] ?? null;
      if (data.status === "started" && waiting !== null && waiting.callId === data.callId && waiting.decision === null) {
        setApproval(data.taskId, null);
      }
    },
  );
  host.on<{
    taskId?: unknown;
    callId?: unknown;
    tool?: unknown;
    summary?: unknown;
    category?: unknown;
    detail?: unknown;
    argsHash?: unknown;
    risk?: unknown;
    reason?: unknown;
    elevated?: unknown;
    jevVerdict?: unknown;
    pluginTool?: unknown;
    patchId?: unknown;
    patch?: unknown;
  }>(
    "ada.chat.approval",
    (data) => {
      if (typeof data?.taskId !== "string" || typeof data.callId !== "string") return;
      if (typeof data.argsHash !== "string" || !/^[a-fA-F0-9]{64}$/.test(data.argsHash) || typeof data.detail !== "string") return;
      // `apply_patch` carries the proposed patch whole; every other call leaves both fields out.
      const patch = asPatch(data.patch);
      const patchId = typeof data.patchId === "string" && data.patchId !== "" ? data.patchId : (patch?.id ?? "");
      const risk = data.risk === "low" || data.risk === "medium" || data.risk === "high" ? data.risk : undefined;
      const reason = typeof data.reason === "string" && data.reason !== "" ? data.reason : undefined;
      const elevated = data.elevated === true ? true : undefined;
      const jevVerdict = typeof data.jevVerdict === "string" && data.jevVerdict !== "" ? data.jevVerdict : undefined;
      const pluginTool = typeof data.pluginTool === "boolean" ? data.pluginTool : undefined;
      setApproval(data.taskId, {
        callId: data.callId,
        tool: typeof data.tool === "string" ? data.tool : "",
        summary: typeof data.summary === "string" ? data.summary : "",
        category: typeof data.category === "string" ? data.category : "",
        detail: data.detail,
        argsHash: data.argsHash,
        ...(risk === undefined ? {} : { risk }),
        ...(reason === undefined ? {} : { reason }),
        ...(elevated === undefined ? {} : { elevated }),
        ...(jevVerdict === undefined ? {} : { jevVerdict }),
        ...(pluginTool === undefined ? {} : { pluginTool }),
        decision: null,
        ...(patch === null ? {} : { patch }),
        ...(patchId === "" ? {} : { patchId }),
      });
    },
  );
  host.on<{ ok?: unknown; taskId?: unknown; error?: unknown; patch?: unknown }>("ada.chat.patch", (data) => {
    // A refused decision leaves the review open with its reason; a taken one settles the waiting call.
    if (data?.ok === false) {
      const taskId = typeof data.taskId === "string" ? data.taskId : "";
      if (taskId !== "") clearPatchDeciding(taskId);
      chatError.set({ taskId, message: typeof data.error === "string" ? data.error : t("chatFailed") });
      return;
    }
    // Without `ok` it is the propose of a running turn: the approval event carries that card.
    if (data?.ok !== true) return;
    const patch = asPatch(data.patch);
    if (patch === null) return;
    clearPatchDeciding(patch.taskId);
    const approval = approvals()[patch.taskId] ?? null;
    if (approval !== null && (approval.patch?.id ?? approval.patchId ?? "") === patch.id) setApproval(patch.taskId, null);
  });
  host.on<{ taskId?: unknown; questionId?: unknown; question?: unknown; agent?: unknown }>(
    "ada.chat.question",
    (data) => {
      if (typeof data?.taskId !== "string" || typeof data.questionId !== "string" || data.questionId === "") return;
      const question = asQuestion(data.question);
      if (question === null) return;
      const list = liveQuestions()[data.taskId] ?? [];
      const item: TaskQuestion = {
        taskId: data.taskId,
        questionId: data.questionId,
        question,
        agent: typeof data.agent === "string" ? data.agent : "",
        at: Date.now(),
      };
      liveQuestions.set({
        ...liveQuestions(),
        [data.taskId]: [...list.filter((one) => one.questionId !== item.questionId), item],
      });
    },
  );
  host.on<{
    taskId?: unknown;
    callId?: unknown;
    runtime?: unknown;
    model?: unknown;
    reason?: unknown;
    alternatives?: unknown;
  }>(
    "ada.chat.refusal",
    (data) => {
      if (typeof data?.taskId !== "string" || data.taskId === "" || typeof data.callId !== "string" || data.callId === "") return;
      const alternatives: RefusalAlternative[] = Array.isArray(data.alternatives)
        ? data.alternatives.flatMap((entry) => {
            if (typeof entry !== "object" || entry === null) return [];
            const row = entry as Record<string, unknown>;
            const runtime = typeof row.runtime === "string" ? row.runtime.trim() : "";
            const model = typeof row.model === "string" ? row.model.trim() : "";
            return runtime !== "" && model !== "" ? [{ runtime, model }] : [];
          })
        : [];
      setRefusal(data.taskId, {
        taskId: data.taskId,
        callId: data.callId,
        runtime: typeof data.runtime === "string" ? data.runtime : "",
        model: typeof data.model === "string" ? data.model : "",
        reason: typeof data.reason === "string" ? data.reason : "",
        alternatives,
        decision: null,
      });
    },
  );
  host.on<{ taskId?: unknown; error?: unknown }>("ada.chat.error", (data) => {
    const id = typeof data?.taskId === "string" ? data.taskId : "";
    const message = typeof data?.error === "string" ? data.error : t("chatFailed");
    chatError.set({ taskId: id, message });
    if (id === "") {
      approvals.set({});
      refusals.set({});
      liveQuestions.set({});
      revertAnswers("");
      return;
    }
    turning.set({ ...turning(), [id]: false });
    doneAt.set({ ...doneAt(), [id]: snapshot().revision });
    setApproval(id, null);
    setRefusal(id, null);
    clearLiveQuestions(id);
    // A question whose answer the host refused is open again; one it took is gone from the snapshot.
    revertAnswers(id);
  });
  host.on<Partial<TaskHistoryPage> & { error?: unknown }>("ada.task.history", applyHistory);
  host.on<TaskPlanGenerateReply>("ada.task.plan.generate", applyPlanGenerate);
  host.on<{ ok?: unknown; taskId?: unknown; error?: unknown }>("ada.task.opened", (data) => {
    if (data?.ok !== false || typeof data?.error !== "string") return;
    chatError.set({
      taskId: typeof data.taskId === "string" ? data.taskId : "",
      message: data.error,
    });
  });
  keymap.bind(
    {
      "ctrl+enter": () => {
        if (screen() !== "task" || settingBool("enterToSend")) return;
        composerSend?.();
      },
    },
    { when: "always" },
  );
  effect(() => {
    // Track only the snapshot revision. The helpers below read and write several signals; doing
    // that untracked avoids an effect that keeps changing what it reads.
    snapshot().revision;
    untracked(() => {
      rememberOpen();
      settleDrafts();
    });
  });
  effect(() => {
    const id = selectedTaskId();
    const rows = conversation();
    if (id !== followId) {
      followId = id;
      userScrolled = false;
      lastOffset = null;
      lastScrollGap = 0;
    }
    arm = true;
    if (canFollowTranscript() && rows.length > 0) untracked(jumpToEnd);
  });
}
