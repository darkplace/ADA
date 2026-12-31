import { cleanup, computed, effect, host, keymap, signal, untracked, type ListRef } from "nsh";
import { screen, selectedTaskId, settingBool, settingStr, snapshot, t } from "./store";
import type { Answer, Attachment, ChatMessage, ChatQuestion, ChatRefusal, Patch, PatchFile, PatchState, RefusalAlternative, SnapshotAnsweredQuestion, Task, TaskContext, TaskEventRow, TaskHistoryPage, TaskPlanGenerateReply, TaskQuestion } from "./types";

export interface Draft {
  attachments?: PendingAttachment[];
  user: string;
  assistant: string;
  /** The announced id of the reply being drafted, kept across `ada.chat.done` until it settles. */
  replyId?: string;
  /** Arrival order of the first text chunk of the current step, so text keeps its natural place among live reasoning/tools. */
  assistantSeq?: number;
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
  /** Earlier live ids of the same row, so expansion state follows a live row into its stored row. */
  aliasIds?: string[];
}

/** What a tool card shows. `name` is empty when only a persisted row is known and it stored no tool. */
export interface ToolCard {
  callId: string;
  name: string;
  status: ToolStatus | "";
  summary: string;
  /** Arrival order inside the live turn, so reasoning and tool cards keep their timeline order. */
  seq?: number;
}

export type ToolStatus = "started" | "completed" | "failed" | "cancelled" | "finished" | "denied";

export const TOOL_STATUSES: readonly ToolStatus[] = ["started", "completed", "failed", "cancelled", "finished", "denied"];

export function normalizeToolStatus(value: unknown): ToolStatus | "" {
  return TOOL_STATUSES.find((status) => status === value) ?? "";
}

export const isTerminalToolStatus = (status: ToolStatus | ""): boolean =>
  status !== "" && status !== "started";

export const ACTIVITY_PHASES = [
  "requesting",
  "streamingText",
  "streamingReasoning",
  "runningTool",
  "awaitingApproval",
  "retrying",
  "finishing",
] as const;

export type ChatActivityPhase = (typeof ACTIVITY_PHASES)[number];

export interface ChatActivity {
  turnId: string;
  phase: ChatActivityPhase;
  tool?: string;
  toolCallId?: string;
}

export const TURN_OUTCOMES = ["completed", "failed", "cancelled", "emptyResponse", "iterationLimit"] as const;

export type TurnOutcome = (typeof TURN_OUTCOMES)[number];

export function asTurnOutcome(value: unknown): TurnOutcome | null {
  return TURN_OUTCOMES.find((outcome) => outcome === value) ?? null;
}

interface LiveTurnMeta {
  turnId: string;
  step: number;
  stepKey: string;
}

interface LiveReasoningRow {
  id: string;
  text: string;
  seq: number;
  turnId: string;
  /** Earlier live ids of this same reasoning, kept so a user's expansion choice follows a rename. */
  aliasIds?: string[];
}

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
  /** Identity of the posted decision while it is on its way. */
  requestId?: string;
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
  /** Identity of the posted answer while it is on its way. */
  requestId?: string;
}

export const PERMISSION_MODES = ["safety", "auto", "ask"] as const;

const drafts = signal<Record<string, Draft>>({});
const turning = signal<Record<string, boolean>>({});
/** Snapshot revision observed when the turn finished. A later revision is the persisted result. */
const doneAt = signal<Record<string, number | null>>({});
/** Live tool calls of the running turn, by task. Dropped when the turn settles into stored rows. */
const liveTools = signal<Record<string, ToolCard[]>>({});
/** Live reasoning of the running turn, by task, in arrival order. */
const liveReasoning = signal<Record<string, LiveReasoningRow[]>>({});
/** Current phase of the running turn, by task (`ada.chat.activity`). */
const activities = signal<Record<string, ChatActivity>>({});
/** Terminal outcome announced for the last turn of each task (`ada.chat.done`). */
const turnOutcomes = signal<Record<string, { turnId: string; outcome: TurnOutcome }>>({});
/** Tasks whose last turn reached a terminal state, so late stream events cannot re-arm running. Cleared when a new turn starts. */
const terminalTurns = signal<Record<string, boolean>>({});
/** Per-task metadata of the turn in flight: its turn id and the current step key. */
const turnMeta = new Map<string, LiveTurnMeta>();
const liveSeq = new Map<string, number>();
interface PendingSend {
  id: number;
  /** Identity sent with the post; the host echoes it on started, rejection and terminal error. */
  requestId: string;
  user: string;
  attachments: PendingAttachment[];
  prior: Draft | undefined;
  /** User message ids already stored when this send was posted, to spot its own persisted row. */
  knownUserIds: Set<string>;
}

/** Sends posted and not yet announced by their own started turn or terminal error, oldest first. */
const pendingSends = new Map<string, PendingSend[]>();
/** Identity of the continue turn in flight for each task, until the host starts or rejects it. */
const pendingContinues = new Map<string, string>();
let pendingSendSeq = 0;
let chatRequestSeq = 0;

/** A fresh identity for one post; the host echoes it back so its answer never matches another. */
function newRequestId(prefix = "chat"): string {
  try {
    const uuid = crypto.randomUUID();
    if (typeof uuid === "string") return `${prefix}-${uuid}`.slice(0, 200);
  } catch {
    // Fall through to the counter when the runtime has no UUID source.
  }
  return `${prefix}-${++chatRequestSeq}-${Date.now()}`.slice(0, 200);
}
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
const patchDeciding = signal<Record<string, { taskId: string; decision: PatchDecision; requestId?: string }>>({});
/** Questions announced by a running turn, by task, oldest first. */
const liveQuestions = signal<Record<string, TaskQuestion[]>>({});
/** Questions answered here, by task and question id: the card keeps their compact line. */
const answeredQuestions = signal<Record<string, Record<string, { item: TaskQuestion; answer: Answer; origin: string; requestId?: string }>>>({});
/** Why the host refused a question-answer post, by question id; the card stays answerable. */
export const questionErrors = signal<Record<string, string>>({});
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
/** Unsent text of a failed user save, per task. Consumed once when the composer applies it. */
export const composerSeed = signal<Record<string, { text: string; attachments: PendingAttachment[] }>>({});
/** Per-task composer text. A missing key shows that task's seed (a failed send puts the text back). */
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
  if (terminalTurns()[id] === true) return false;
  return turning()[id] === true || snapshot().tasks.find((task) => task.id === id)?.state === "running";
}

function markTerminal(id: string): void {
  if (terminalTurns()[id] === true) return;
  terminalTurns.set({ ...terminalTurns(), [id]: true });
}

function clearTerminal(id: string): void {
  if (terminalTurns()[id] === undefined) return;
  const next = { ...terminalTurns() };
  delete next[id];
  terminalTurns.set(next);
}

/** A late stream event after the task's terminal outcome must not start or re-arm its turn. */
function lateAfterTerminal(id: string, turnId = ""): boolean {
  if (terminalTurns()[id] === true) return true;
  const live = turnOutcomes()[id];
  if (live === undefined) return false;
  if (turnId !== "" && live.turnId !== "" && turnId !== live.turnId) return false;
  return true;
}

const finiteNumber = (value: unknown): value is number => typeof value === "number" && Number.isFinite(value);

/** Fields shared by `ada.chat.usage` and the terminal payloads, mapped onto `TaskContext`. */
function usagePatch(data: {
  contextTokens?: unknown;
  maxContextTokens?: unknown;
  inputTokens?: unknown;
  outputTokens?: unknown;
  cacheTokens?: unknown;
  costUsd?: unknown;
  costKnown?: unknown;
  compacting?: unknown;
}): Partial<TaskContext> {
  const patch: Partial<TaskContext> = {};
  if (finiteNumber(data.contextTokens)) patch.contextTokens = data.contextTokens;
  if (finiteNumber(data.maxContextTokens)) patch.maxContextTokens = data.maxContextTokens;
  if (finiteNumber(data.inputTokens)) patch.tokensIn = data.inputTokens;
  if (finiteNumber(data.outputTokens)) patch.tokensOut = data.outputTokens;
  if (finiteNumber(data.cacheTokens)) patch.cacheTokens = data.cacheTokens;
  if (finiteNumber(data.costUsd)) patch.costUsd = data.costUsd;
  if (typeof data.costKnown === "boolean") patch.costKnown = data.costKnown;
  if (typeof data.compacting === "boolean") patch.compacting = data.compacting;
  return patch;
}

function mergeLiveContext(id: string, patch: Partial<TaskContext>): void {
  if (Object.keys(patch).length === 0) return;
  liveTurnContext.set({ ...liveTurnContext(), [id]: { ...liveTurnContext()[id], ...patch } });
}

export function taskTurnContext(id: string): TaskContext | null {
  if (id === "") return null;
  const open = snapshot().openTask;
  const snapCtx = open?.id === id ? (open.context ?? null) : null;
  const live = liveTurnContext()[id];
  const task = snapshot().tasks.find((row) => row.id === id);
  const providerMax = snapshot().providers.find((p) => p.id === task?.provider)?.contextTokens ?? undefined;
  if (snapCtx === null && live === undefined && providerMax === undefined) return null;
  const tokensOut = live?.tokensOut ?? snapCtx?.tokensOut;
  const contextTokens = live?.contextTokens ?? snapCtx?.contextTokens;
  const maxContextTokens = live?.maxContextTokens ?? snapCtx?.maxContextTokens ?? providerMax;
  const costUsd = live?.costUsd ?? snapCtx?.costUsd;
  const costKnown = live?.costKnown ?? snapCtx?.costKnown;
  // Only the running turn's live events drive compaction: a persisted snapshot is idle state and
  // must never reload a stale indicator.
  return {
    tokensIn: live?.tokensIn ?? snapCtx?.tokensIn ?? 0,
    cacheTokens: live?.cacheTokens ?? snapCtx?.cacheTokens ?? 0,
    ...(tokensOut !== undefined ? { tokensOut } : {}),
    ...(contextTokens !== undefined ? { contextTokens } : {}),
    ...(maxContextTokens !== undefined ? { maxContextTokens } : {}),
    ...(costUsd !== undefined ? { costUsd } : {}),
    ...(costKnown !== undefined ? { costKnown } : {}),
    ...(live?.compacting === true ? { compacting: true } : {}),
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

/** The live activity of a task's running turn, or null when none arrived. */
export function taskActivity(id: string): ChatActivity | null {
  if (id === "") return null;
  return activities()[id] ?? null;
}

function setActivity(id: string, activity: ChatActivity | null): void {
  const current = activities()[id] ?? null;
  if (current === activity) return;
  const next = { ...activities() };
  if (activity === null) delete next[id];
  else next[id] = activity;
  activities.set(next);
}

function outcomeFromSnapshot(id: string): TurnOutcome | null {
  const open = snapshot().openTask;
  const task = snapshot().tasks.find((row) => row.id === id);
  const sources: unknown[] = [];
  if (open?.id === id) {
    sources.push(open.turnOutcome, open.outcome, open.lastOutcome, open.lastTurnOutcome, open.turn_outcome);
  }
  if (task !== undefined) {
    sources.push(task.turnOutcome, task.outcome, task.lastOutcome, task.lastTurnOutcome, task.turn_outcome);
  }
  for (const source of sources) {
    const outcome = asTurnOutcome(source);
    if (outcome !== null) return outcome;
  }
  return null;
}

/** The terminal outcome of the task's last turn: live from `ada.chat.done`, else the snapshot's once the task is not running. */
export function taskOutcome(id: string): TurnOutcome | null {
  if (id === "") return null;
  const live = turnOutcomes()[id];
  if (live !== undefined) return live.outcome;
  const task = snapshot().tasks.find((row) => row.id === id);
  if (task?.state === "running") return null;
  return outcomeFromSnapshot(id);
}

/** The outcome announced for the task's last finished turn, without the snapshot fallback. */
export function liveTurnOutcome(id: string): TurnOutcome | null {
  if (id === "") return null;
  return turnOutcomes()[id]?.outcome ?? null;
}

function setOutcome(id: string, outcome: TurnOutcome, turnId = ""): void {
  turnOutcomes.set({ ...turnOutcomes(), [id]: { turnId, outcome } });
}

function clearOutcome(id: string): void {
  if (turnOutcomes()[id] === undefined) return;
  const next = { ...turnOutcomes() };
  delete next[id];
  turnOutcomes.set(next);
}

/** Earlier live ids of a stored reasoning row, so expansion choices follow it after the draft clears. */
const storedReasoningAliases = new Map<string, string[]>();
/** Live ids whose text was not stored yet when the turn ended, matched by text when the snapshot lands. */
const pendingReasoningAliases = new Map<string, { text: string; ids: string[] }[]>();

function aliasKey(taskId: string, messageId: string): string {
  return `${taskId}:${messageId}`;
}

function addStoredReasoningAliases(taskId: string, message: ChatMessage, ids: readonly string[]): void {
  const reasoningId = `${message.id}:reasoning`;
  const key = aliasKey(taskId, message.id);
  const next = [...(storedReasoningAliases.get(key) ?? [])];
  for (const aliasId of ids) {
    if (aliasId !== reasoningId && !next.includes(aliasId)) next.push(aliasId);
  }
  if (next.length > 0) storedReasoningAliases.set(key, next);
}

function storedReasoningAliasesOf(taskId: string, message: ChatMessage): string[] {
  return storedReasoningAliases.get(aliasKey(taskId, message.id)) ?? [];
}

function pendingReasoningAliasesOf(taskId: string, text: string): string[] {
  const out: string[] = [];
  for (const record of pendingReasoningAliases.get(taskId) ?? []) {
    if (record.text !== text) continue;
    for (const id of record.ids) if (!out.includes(id)) out.push(id);
  }
  return out;
}

function setLiveReasoningList(id: string, entries: LiveReasoningRow[]): void {
  const current = liveReasoning();
  if (current[id] === undefined && entries.length === 0) return;
  const next = { ...current };
  if (entries.length === 0) delete next[id];
  else next[id] = entries;
  liveReasoning.set(next);
}

function clearLiveReasoning(id: string): void {
  setLiveReasoningList(id, []);
}

function findStoredReasoning(taskId: string, text: string): ChatMessage | undefined {
  return storedMessages(taskId).find(
    (message) => message.role === "assistant" && typeof message.reasoning === "string" && message.reasoning === text,
  );
}

/** Moves live reasoning matched to stored messages into the alias map and removes it from the live list. */
function reconcileMatchedReasoning(taskId: string): void {
  const entries = liveReasoning()[taskId] ?? [];
  const remaining: LiveReasoningRow[] = [];
  let changed = false;
  for (const entry of entries) {
    const stored = findStoredReasoning(taskId, entry.text);
    if (stored === undefined) {
      remaining.push(entry);
      continue;
    }
    addStoredReasoningAliases(taskId, stored, [entry.id, ...(entry.aliasIds ?? [])]);
    changed = true;
  }
  if (changed) setLiveReasoningList(taskId, remaining);
  const pending = pendingReasoningAliases.get(taskId);
  if (pending !== undefined) {
    const left: { text: string; ids: string[] }[] = [];
    for (const record of pending) {
      const stored = findStoredReasoning(taskId, record.text);
      if (stored === undefined) {
        left.push(record);
        continue;
      }
      addStoredReasoningAliases(taskId, stored, record.ids);
    }
    if (left.length > 0) pendingReasoningAliases.set(taskId, left);
    else pendingReasoningAliases.delete(taskId);
  }
}

/**
 * Ends live reasoning for a turn: matched entries transfer their aliases to the stored row, and any
 * unmatched entry stops being shown (never a draft row after the turn). Pending aliases are kept when
 * the snapshot with the final stored row has not arrived yet.
 */
function settleLiveReasoning(taskId: string, keepPendingAliases: boolean): void {
  reconcileMatchedReasoning(taskId);
  const entries = liveReasoning()[taskId] ?? [];
  if (entries.length === 0) return;
  const pending = [...(pendingReasoningAliases.get(taskId) ?? [])];
  for (const entry of entries) {
    const stored = findStoredReasoning(taskId, entry.text);
    const ids = [entry.id, ...(entry.aliasIds ?? [])];
    if (stored !== undefined) addStoredReasoningAliases(taskId, stored, ids);
    else if (keepPendingAliases && entry.text.trim() !== "") pending.push({ text: entry.text, ids });
  }
  if (pending.length > 0) pendingReasoningAliases.set(taskId, pending);
  else pendingReasoningAliases.delete(taskId);
  clearLiveReasoning(taskId);
}

function nextSeq(id: string): number {
  const seq = (liveSeq.get(id) ?? 0) + 1;
  liveSeq.set(id, seq);
  return seq;
}

function resetTurnMeta(id: string, turnId: string): void {
  turnMeta.set(id, { turnId, step: 0, stepKey: "0" });
  liveSeq.set(id, 0);
}

/** Coalesced cadence for live assistant and reasoning text updates. */
export const STREAM_THROTTLE_MS = 100;

interface PendingReasoningDelta {
  taskId: string;
  id: string;
  text: string;
  seq: number;
  turnId: string;
  aliasIds?: string[];
}

const pendingAssistant = new Map<string, string>();
const pendingReasoning = new Map<string, PendingReasoningDelta>();
let streamTimer: ReturnType<typeof setTimeout> | null = null;

function pendingReasoningKey(taskId: string, id: string): string {
  return `${taskId}\u0000${id}`;
}

/** Publishes the accumulated live text once per throttle window. */
function applyStreamText(): void {
  const assistant = [...pendingAssistant.entries()];
  pendingAssistant.clear();
  if (assistant.length > 0) {
    const current = drafts();
    const next = { ...current };
    let changed = false;
    for (const [taskId, chunk] of assistant) {
      if (chunk === "") continue;
      const base = next[taskId] ?? current[taskId] ?? { user: "", assistant: "" };
      const announced = replyStarted()[taskId];
      const seq = base.assistant === "" && base.assistantSeq === undefined ? nextSeq(taskId) : base.assistantSeq;
      next[taskId] = {
        ...base,
        assistant: base.assistant + chunk,
        ...(seq !== undefined ? { assistantSeq: seq } : {}),
        ...(base.replyId === undefined && announced !== undefined ? { replyId: announced } : {}),
      };
      changed = true;
    }
    if (changed) drafts.set(next);
  }
  const reasoning = [...pendingReasoning.values()];
  pendingReasoning.clear();
  if (reasoning.length === 0) return;
  const currentReasoning = liveReasoning();
  const nextReasoning = { ...currentReasoning };
  let changed = false;
  for (const delta of reasoning) {
    const entries = nextReasoning[delta.taskId] ?? currentReasoning[delta.taskId] ?? [];
    const prior = entries.find((entry) => entry.id === delta.id);
    // Whitespace-only deltas with no live row create nothing: a tool-call-only step has no reasoning row.
    if (prior === undefined && delta.text.trim() === "") continue;
    const entry: LiveReasoningRow =
      prior === undefined
        ? {
            id: delta.id,
            text: delta.text,
            seq: delta.seq,
            turnId: delta.turnId,
            ...(delta.aliasIds !== undefined && delta.aliasIds.length > 0 ? { aliasIds: delta.aliasIds } : {}),
          }
        : { ...prior, text: prior.text + delta.text };
    nextReasoning[delta.taskId] = prior === undefined ? [...entries, entry] : entries.map((one) => (one.id === delta.id ? entry : one));
    changed = true;
  }
  if (changed) liveReasoning.set(nextReasoning);
}

/** Publishes pending live text now (step or turn end, error, snapshot settle or task switch). */
export function flushStreamText(): void {
  if (streamTimer !== null) {
    clearTimeout(streamTimer);
    streamTimer = null;
  }
  if (pendingAssistant.size === 0 && pendingReasoning.size === 0) return;
  applyStreamText();
}

function scheduleStreamFlush(): void {
  if (streamTimer !== null) return;
  streamTimer = setTimeout(() => {
    streamTimer = null;
    applyStreamText();
  }, STREAM_THROTTLE_MS);
}

/** Drops one task's pending live text without publishing it (a new turn or a reset). */
function dropStreamText(taskId: string): void {
  pendingAssistant.delete(taskId);
  for (const [key, delta] of [...pendingReasoning.entries()]) {
    if (delta.taskId === taskId) pendingReasoning.delete(key);
  }
  if (pendingAssistant.size === 0 && pendingReasoning.size === 0 && streamTimer !== null) {
    clearTimeout(streamTimer);
    streamTimer = null;
  }
}

function clearStreamTimers(): void {
  if (streamTimer !== null) {
    clearTimeout(streamTimer);
    streamTimer = null;
  }
  pendingAssistant.clear();
  pendingReasoning.clear();
}

/** What the composer of a task holds: its own draft, or the seed a failed send put back. */
export function composerDraft(id: string): string {
  const typed = composerText()[id];
  return typed === undefined ? (composerSeed()[id]?.text ?? "") : typed;
}

/** Concatenates attachment lists in order, keeping the first of each path. */
function mergePendingAttachments(...lists: PendingAttachment[][]): PendingAttachment[] {
  const out: PendingAttachment[] = [];
  const seen = new Set<string>();
  for (const list of lists) {
    for (const file of list) {
      if (seen.has(file.path)) continue;
      seen.add(file.path);
      out.push(file);
    }
  }
  return out;
}

/**
 * Puts unsent text back once, ahead of anything the person already typed or seeded, without
 * overwriting or dropping either; attachments are merged without duplicates.
 */
function seedComposerOnce(taskId: string, text: string, attachments: PendingAttachment[] = []): void {
  if (text.trim() === "" && attachments.length === 0) return;
  const existingSeed = composerSeed()[taskId];
  if (existingSeed !== undefined) {
    const already = text === "" || existingSeed.text === text || existingSeed.text.startsWith(`${text}\n\n`);
    const joined = already ? existingSeed.text : text !== "" && existingSeed.text !== "" ? `${text}\n\n${existingSeed.text}` : text !== "" ? text : existingSeed.text;
    composerSeed.set({
      ...composerSeed(),
      [taskId]: { text: joined, attachments: mergePendingAttachments(attachments, existingSeed.attachments) },
    });
    return;
  }
  const typed = composerText()[taskId];
  if (typed !== undefined && typed !== "") {
    const already = text === "" || typed === text || typed.startsWith(`${text}\n\n`);
    const joined = already ? typed : `${text}\n\n${typed}`;
    composerText.set({ ...composerText(), [taskId]: joined });
    if (attachments.length > 0) {
      const held = composerAttachments()[taskId] ?? [];
      composerAttachments.set({ ...composerAttachments(), [taskId]: mergePendingAttachments(attachments, held) });
    }
    return;
  }
  composerSeed.set({ ...composerSeed(), [taskId]: { text, attachments } });
}

/** Moves the task's seed into its composer and drops the seed, so it is applied exactly once. */
export function applyComposerSeed(taskId: string): void {
  const seed = composerSeed()[taskId];
  if (seed === undefined) return;
  const nextSeed = { ...composerSeed() };
  delete nextSeed[taskId];
  composerSeed.set(nextSeed);
  const typed = composerText()[taskId];
  if (typed === undefined || typed === "") {
    if (seed.text !== "") composerText.set({ ...composerText(), [taskId]: seed.text });
  } else if (seed.text !== "" && typed !== seed.text && !typed.startsWith(`${seed.text}\n\n`)) {
    // The seed is unsent text restored ahead of what the person typed; keep both.
    composerText.set({ ...composerText(), [taskId]: `${seed.text}\n\n${typed}` });
  }
  if (seed.attachments.length > 0) {
    const held = composerAttachments()[taskId] ?? [];
    const merged = mergePendingAttachments(seed.attachments, held);
    if (merged.length !== held.length) composerAttachments.set({ ...composerAttachments(), [taskId]: merged });
  }
}

function clearComposerSeed(taskId: string): void {
  if (composerSeed()[taskId] === undefined) return;
  const next = { ...composerSeed() };
  delete next[taskId];
  composerSeed.set(next);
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

function pendingQueue(taskId: string): PendingSend[] {
  return pendingSends.get(taskId) ?? [];
}

function addPendingSend(taskId: string, entry: Omit<PendingSend, "id">): PendingSend {
  const created: PendingSend = { ...entry, id: ++pendingSendSeq };
  pendingSends.set(taskId, [...pendingQueue(taskId), created]);
  return created;
}

function removePendingAt(taskId: string, index: number): PendingSend | undefined {
  const queue = pendingQueue(taskId);
  const entry = queue[index];
  if (entry === undefined) return undefined;
  const rest = queue.filter((_, at) => at !== index);
  // A later send that kept this one's optimistic draft as its fallback now falls back further.
  for (const other of rest) {
    if (other.prior !== undefined && other.prior.user === entry.user && sameAttachments(other.prior.attachments, entry.attachments)) {
      other.prior = entry.prior;
    }
  }
  if (rest.length > 0) pendingSends.set(taskId, rest);
  else pendingSends.delete(taskId);
  return entry;
}

function takeOldestPendingSend(taskId: string): PendingSend | undefined {
  return removePendingAt(taskId, 0);
}

/** Removes the pending send whose identity is `requestId`, with whether it was the newest. */
function takePendingByRequestId(
  taskId: string,
  requestId: string,
): { taskId: string; entry: PendingSend; newest: boolean } | undefined {
  if (requestId === "") return undefined;
  const tasks = taskId !== "" ? [taskId, ...[...pendingSends.keys()].filter((id) => id !== taskId)] : [...pendingSends.keys()];
  for (const id of tasks) {
    const queue = pendingQueue(id);
    const index = queue.findIndex((entry) => entry.requestId === requestId);
    if (index === -1) continue;
    const newest = index === queue.length - 1;
    const entry = removePendingAt(id, index);
    if (entry !== undefined) return { taskId: id, entry, newest };
  }
  return undefined;
}

function storedUserIdsFor(taskId: string, user: string, attachments: PendingAttachment[]): Set<string> {
  const ids = new Set<string>();
  if (taskId === "" || user === "") return ids;
  for (const message of storedMessages(taskId)) {
    if (message.role === "user" && message.body === user && sameAttachments(message.attachments, attachments)) ids.add(message.id);
  }
  return ids;
}

/** A follow-up validation rejection from the host's queue step, which never enters the turn. */
function isSendValidationRejection(message: string): boolean {
  return (
    message.startsWith("Invalid attachment:") ||
    message === "The visible text must be 1 to 2000 characters" ||
    message === "Enter a non-blank message"
  );
}

const rowCache = new Map<string, { sig: string; row: Row }>();
let lastConversationRows: Row[] = [];
let lastConversationTask: string | null = null;

function rowSignature(value: unknown): string {
  try {
    return JSON.stringify(value) ?? "";
  } catch {
    return "";
  }
}

/** Reuses the same row object while its visible content is unchanged, so keyed rows never remount. */
function cachedRow(key: string, sig: string, build: () => Row): Row {
  const hit = rowCache.get(key);
  if (hit !== undefined && hit.sig === sig) return hit.row;
  const row = build();
  rowCache.set(key, { sig, row });
  return row;
}

function storedToolStatus(message: { status?: string | null; toolStatus?: string | null; tool_status?: string | null }): ToolStatus | "" {
  return normalizeToolStatus(message.status ?? message.toolStatus ?? message.tool_status ?? "");
}

/** Persisted rows plus the in-flight user line and assistant text, without a second copy once saved. */
export const conversation = computed((): Row[] => {
  const id = selectedTaskId();
  if (id === null) {
    lastConversationTask = null;
    lastConversationRows = [];
    return [];
  }
  const live = liveTools()[id] ?? [];
  const liveById = new Map(live.map((card) => [card.callId, card]));
  const stored = new Set<string>();
  const rows: Row[] = [];
  const storedReasoningBodies = new Set<string>();
  const liveEntries = liveReasoning()[id] ?? [];
  for (const message of storedMessages(id)) {
    const reasoning = typeof message.reasoning === "string" ? message.reasoning : "";
    if (message.role === "assistant" && reasoning.trim() !== "") {
      storedReasoningBodies.add(reasoning);
      const reasoningId = `${message.id}:reasoning`;
      // The current step keeps the announced reply id, so its live id equals this stored id;
      // an earlier step keeps its live ids as aliases so expansion survives the transition.
      const aliases: string[] = [];
      const addAlias = (aliasId: string): void => {
        if (aliasId !== reasoningId && !aliases.includes(aliasId)) aliases.push(aliasId);
      };
      for (const aliasId of storedReasoningAliasesOf(id, message)) addAlias(aliasId);
      for (const aliasId of pendingReasoningAliasesOf(id, reasoning)) addAlias(aliasId);
      for (const entry of liveEntries) {
        if (entry.text !== reasoning) continue;
        for (const aliasId of [entry.id, ...(entry.aliasIds ?? [])]) addAlias(aliasId);
      }
      rows.push(
        cachedRow(
          `reasoning:${message.id}`,
          rowSignature([reasoningId, id, reasoning, message.createdAt, aliases]),
          () => ({
            id: reasoningId,
            taskId: id,
            role: "thinking",
            body: reasoning,
            createdAt: message.createdAt,
            evidenceCount: 0,
            draft: false,
            ...(aliases.length > 0 ? { aliasIds: aliases } : {}),
          }),
        ),
      );
    }
    // An assistant row with no text has no prose bubble: its reasoning and tool cards carry it.
    if (message.role === "assistant" && message.body.trim() === "") continue;
    const tool =
      message.role === "tool"
        ? (() => {
            const callId = message.callId ?? message.tool_call_id ?? "";
            const seen = liveById.get(callId);
            stored.add(callId);
            const persisted = storedToolStatus(message);
            const seenStatus = seen?.status ?? "";
            const status: ToolStatus =
              persisted !== ""
                ? persisted
                : seenStatus !== "" && seenStatus !== "started"
                  ? seenStatus
                  : "completed";
            return {
              callId,
              name: seen?.name || message.tool || "",
              status,
              summary: seen?.summary ?? "",
            };
          })()
        : undefined;
    const toolId = tool !== undefined && tool.callId !== "" ? `tool:${tool.callId}` : message.id;
    const sig = rowSignature([
      message.id,
      toolId,
      id,
      message.role,
      message.body,
      message.createdAt,
      message.evidenceCount,
      message.attachments ?? [],
      message.context ?? {},
      tool ?? null,
    ]);
    rows.push(
      cachedRow(tool !== undefined ? toolId : `message:${message.id}`, sig, () => ({
        id: toolId,
        taskId: id,
        role: message.role,
        body: message.body,
        createdAt: message.createdAt,
        evidenceCount: message.evidenceCount,
        draft: false,
        attachments: message.attachments,
        context: message.context,
        ...(tool === undefined ? {} : { tool }),
      })),
    );
  }
  const draft = drafts()[id];
  if (draft !== undefined && draft.user !== "") {
    const lastUser = [...rows].reverse().find((row) => row.role === "user");
    if (!(lastUser?.body === draft.user && sameAttachments(lastUser.attachments, draft.attachments))) {
      const draftUser = draft;
      rows.push(
        cachedRow(
          `draft-user:${id}`,
          rowSignature([draftUser.user, draftUser.attachments ?? []]),
          () => ({
            id: `draft-user:${id}`,
            taskId: id,
            attachments: draftUser.attachments,
            role: "user",
            body: draftUser.user,
            createdAt: null,
            evidenceCount: 0,
            draft: true,
          }),
        ),
      );
    }
  }
  // Live reasoning, tool cards and the streaming reply in natural arrival order; a card whose
  // result is stored is merged above, and the draft text keeps the sequence of its first chunk.
  const liveItems: { seq: number; row: Row }[] = [];
  for (const entry of liveEntries) {
    if (entry.text.trim() === "" || storedReasoningBodies.has(entry.text)) continue;
    liveItems.push({
      seq: entry.seq,
      row: cachedRow(
        `live-reasoning:${entry.id}`,
        rowSignature([entry.id, id, entry.text, entry.aliasIds ?? []]),
        () => ({
          id: entry.id,
          taskId: id,
          role: "thinking",
          body: entry.text,
          createdAt: null,
          evidenceCount: 0,
          draft: true,
          ...(entry.aliasIds !== undefined && entry.aliasIds.length > 0 ? { aliasIds: entry.aliasIds } : {}),
        }),
      ),
    });
  }
  for (const card of live) {
    if (stored.has(card.callId)) continue;
    const toolId = card.callId !== "" ? `tool:${card.callId}` : `draft-tool:${card.callId}`;
    liveItems.push({
      seq: card.seq ?? 0,
      row: cachedRow(
        toolId,
        rowSignature([toolId, card.callId, card.name, card.status, card.summary]),
        () => ({
          id: toolId,
          taskId: id,
          role: "tool",
          body: "",
          createdAt: null,
          evidenceCount: 0,
          draft: true,
          tool: card,
        }),
      ),
    });
  }
  if (draft !== undefined && draft.assistant !== "") {
    const last = rows.at(-1);
    const announced = draft.replyId ?? replyStarted()[id] ?? null;
    // Never two rows with one id: once the reply lands, the stored row carries it.
    const already = announced !== null && rows.some((row) => row.id === announced);
    if (!already && !(last?.role === "assistant" && last.body === draft.assistant && !last.draft)) {
      const turn = turnMeta.get(id);
      const draftId = announced ?? (turn !== undefined && turn.turnId !== "" ? `draft-assistant:${turn.turnId}` : `draft-assistant:${id}`);
      const assistant = draft.assistant;
      liveItems.push({
        seq: draft.assistantSeq ?? Number.MAX_SAFE_INTEGER,
        row: cachedRow(
          `draft-assistant:${draftId}`,
          rowSignature([draftId, id, assistant]),
          () => ({
            // The id the row will keep: announced by `ada.chat.started` before the first token.
            id: draftId,
            taskId: id,
            role: "assistant",
            body: assistant,
            createdAt: null,
            evidenceCount: 0,
            draft: true,
          }),
        ),
      });
    }
  }
  liveItems.sort((left, right) => left.seq - right.seq);
  for (const item of liveItems) rows.push(item.row);
  if (
    lastConversationTask === id &&
    lastConversationRows.length === rows.length &&
    rows.every((row, index) => row === lastConversationRows[index])
  ) {
    return lastConversationRows;
  }
  lastConversationTask = id;
  lastConversationRows = rows;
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
  clearComposerSeed(taskId);
  // The shell trims what it shows, so the row compared against the stored one is trimmed too; a
  // display that trims to nothing is no display, and the line is the text itself.
  const fallback = () => t("chat.attachedFiles").replace("{count}", String(held.length));
  // The legacy shows at most 2000 characters of the draft; the host refuses a longer display.
  const shown = (display ?? clean).trim().slice(0, 2000) || (held.length ? fallback() : clean);
  const priorDraft = drafts()[taskId];
  const priorAssistant = alreadyTurning ? (priorDraft?.assistant ?? "") : "";
  drafts.set({
    ...drafts(),
    [taskId]: {
      user: shown,
      assistant: priorAssistant,
      attachments: held,
      ...(alreadyTurning && priorDraft?.replyId !== undefined ? { replyId: priorDraft.replyId } : {}),
      ...(alreadyTurning && priorDraft?.assistantSeq !== undefined ? { assistantSeq: priorDraft.assistantSeq } : {}),
    },
  });
  if (!alreadyTurning) {
    // Until this turn's reply is announced, its row is named by the task alone.
    const started = { ...replyStarted() };
    delete started[taskId];
    replyStarted.set(started);
    dropStreamText(taskId);
    setLive(taskId, []);
    clearLiveReasoning(taskId);
    pendingReasoningAliases.delete(taskId);
    setActivity(taskId, null);
    clearOutcome(taskId);
    turnMeta.delete(taskId);
    liveSeq.set(taskId, 0);
    clearLiveQuestions(taskId);
    setApproval(taskId, null);
    setRefusal(taskId, null);
  }
  clearTerminal(taskId);
  turning.set({ ...turning(), [taskId]: true });
  doneAt.set({ ...doneAt(), [taskId]: null });
  const requestId = newRequestId("chat-send");
  try {
    host.post("ada.chat.send", {
      taskId,
      requestId,
      text: body,
      ...(shown === body ? {} : { display: shown }),
      ...(paths.length ? { attachments: paths } : {}),
    });
    composerAttachments.set({ ...composerAttachments(), [taskId]: [] });
    composerMedia.set({ ...composerMedia(), [taskId]: [] });
    if (!alreadyTurning) pendingSends.delete(taskId);
    addPendingSend(taskId, {
      requestId,
      user: shown,
      attachments: held,
      prior: priorDraft,
      knownUserIds: storedUserIdsFor(taskId, shown, held),
    });
    // Sending a message always returns the reader to the newest line and resumes follow.
    jumpTranscriptToEnd();
  } catch {
    if (!alreadyTurning) turning.set({ ...turning(), [taskId]: false });
    const nextDrafts = { ...drafts() };
    if (priorDraft === undefined) delete nextDrafts[taskId];
    else nextDrafts[taskId] = priorDraft;
    drafts.set(nextDrafts);
    chatError.set({ taskId, message: t("work.error") });
    seedComposerOnce(taskId, shown, held);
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
  const nextDrafts = { ...drafts() };
  delete nextDrafts[taskId];
  drafts.set(nextDrafts);
  dropStreamText(taskId);
  setLive(taskId, []);
  clearLiveReasoning(taskId);
  pendingReasoningAliases.delete(taskId);
  setActivity(taskId, null);
  clearOutcome(taskId);
  turnMeta.delete(taskId);
  liveSeq.set(taskId, 0);
  clearLiveQuestions(taskId);
  setApproval(taskId, null);
  setRefusal(taskId, null);
  clearTerminal(taskId);
  turning.set({ ...turning(), [taskId]: true });
  doneAt.set({ ...doneAt(), [taskId]: null });
  const requestId = newRequestId("chat-continue");
  jumpTranscriptToEnd();
  pendingContinues.set(taskId, requestId);
  try {
    host.post("ada.chat.continue", { taskId, requestId });
  } catch {
    pendingContinues.delete(taskId);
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
  const requestId = newRequestId("chat-refusal");
  setRefusal(taskId, {
    ...refusal,
    decision: action,
    requestId,
    ...(alternative === undefined ? {} : { chosen: alternative }),
  });
  try {
    host.post("ada.chat.refusal.answer", {
      taskId,
      callId: refusal.callId,
      action,
      requestId,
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
  const requestId = newRequestId("chat-approval");
  setApproval(taskId, {
    ...approval,
    decision,
    requestId,
    ...(options?.args !== undefined ? { editedArgs: options.args } : {}),
    ...(cleanReason !== undefined && cleanReason !== "" ? { rejectReason: cleanReason } : {}),
  });
  try {
    host.post("ada.chat.approval.resolve", {
      taskId,
      callId: approval.callId,
      decision,
      argsHash: approval.argsHash,
      requestId,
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
  const requestId = newRequestId("chat-patch");
  patchDeciding.set({ ...patchDeciding(), [patch.id]: { taskId: patch.taskId, decision, requestId } });
  try {
    host.post("ada.chat.patch.decide", { taskId: patch.taskId, patchId: patch.id, decision, requestId });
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
  if (
    kind === "choice" &&
    (choices === undefined ||
      choices.length < 2 ||
      choices.length > 5 ||
      typeof fallback !== "string" ||
      !choices.includes(fallback))
  ) {
    return null;
  }
  if (kind === "yesno" && typeof fallback !== "boolean") return null;
  if (kind === "number" && typeof fallback !== "number") return null;
  if (kind === "text" && typeof fallback !== "string") return null;
  return { prompt, reason, kind, ...(choices === undefined ? {} : { choices }), default: fallback };
}

/** The compact line of a question answered here, or nothing while it waits. */
function answeredLine(record: { answer: Answer; origin: string } | undefined): { answered?: { answer: Answer; origin: string } } {
  return record === undefined ? {} : { answered: { answer: record.answer, origin: record.origin } };
}

/** Settled questions the snapshot carries for a task, keyed by question id and sanitized. */
function snapshotAnswered(task: Task | undefined): Map<string, SnapshotAnsweredQuestion> {
  const rows = new Map<string, SnapshotAnsweredQuestion>();
  for (const row of task?.answeredQuestions ?? []) {
    if (typeof row.questionId !== "string" || row.questionId === "") continue;
    const question = asQuestion(row.question);
    const answer = asAnswer(row.answer);
    if (question === null || answer === null) continue;
    rows.set(row.questionId, {
      questionId: row.questionId,
      question,
      agent: typeof row.agent === "string" ? row.agent : "",
      ...(typeof row.at === "number" ? { at: row.at } : {}),
      answer,
      origin: typeof row.origin === "string" ? row.origin : "",
    });
  }
  return rows;
}

/**
 * The questions of a task, oldest first: the pending ones the snapshot carries or a running turn
 * announced, and the settled ones, rebuilt from the snapshot's answered records after a reload or
 * restart. The in-memory answers only bridge the gap until the snapshot carries the record.
 */
export function questionItems(id: string, task = snapshot().tasks.find((row) => row.id === id)): QuestionItem[] {
  // The snapshot's rows have no task id: the card is shown inside its task, so it is stamped here.
  const pending: TaskQuestion[] = (task?.questions ?? []).map((row) => ({ ...row, taskId: id }));
  for (const question of liveQuestions()[id] ?? []) {
    if (!pending.some((one) => one.questionId === question.questionId)) pending.push(question);
  }
  const persisted = snapshotAnswered(task);
  const optimistic = answeredQuestions()[id] ?? {};
  const items: QuestionItem[] = pending.map((question) => ({
    ...question,
    at: question.at ?? 0,
    ...answeredLine(persisted.get(question.questionId) ?? optimistic[question.questionId]),
  }));
  for (const [questionId, record] of persisted) {
    if (items.some((one) => one.questionId === questionId)) continue;
    items.push({
      taskId: id,
      questionId,
      question: record.question,
      agent: record.agent,
      at: record.at ?? 0,
      ...answeredLine(record),
    });
  }
  for (const [questionId, record] of Object.entries(optimistic)) {
    if (items.some((one) => one.questionId === questionId)) continue;
    items.push({ ...record.item, at: record.item.at ?? 0, ...answeredLine(record) });
  }
  return items.sort((left, right) => left.at - right.at);
}

/** Forgets the refusal shown on one question's card once the person tries again. */
export function clearQuestionError(questionId: string): void {
  if (questionId === "" || questionErrors()[questionId] === undefined) return;
  const next = { ...questionErrors() };
  delete next[questionId];
  questionErrors.set(next);
}

/** Keeps the refusal message on the pending card without ending the turn. */
function setQuestionError(questionId: string, message: string): void {
  questionErrors.set({ ...questionErrors(), [questionId]: message });
}

/**
 * Posts the answer once. A post the host refuses throws here, so the card keeps the question and
 * shows what went wrong; a question answered is kept for its compact line, with origin `user`.
 */
export function answerQuestion(item: QuestionItem, answer: Answer): void {
  clearQuestionError(item.questionId);
  const requestId = newRequestId("chat-question");
  host.post("ada.chat.question.answer", { taskId: item.taskId, questionId: item.questionId, answer, requestId });
  const task = { ...(answeredQuestions()[item.taskId] ?? {}) };
  task[item.questionId] = {
    item: { taskId: item.taskId, questionId: item.questionId, question: item.question, agent: item.agent, at: item.at },
    answer,
    origin: "user",
    requestId,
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

/** Drops the compact line of the one question answer whose post `requestId` was refused. */
function revertAnswerByRequestId(requestId: string): boolean {
  if (requestId === "") return false;
  const answered = answeredQuestions();
  let changed = false;
  const next = { ...answered };
  for (const [taskId, records] of Object.entries(answered)) {
    const hit = Object.entries(records).find(([, record]) => record.requestId === requestId);
    if (hit === undefined) continue;
    const kept = { ...records };
    delete kept[hit[0]];
    changed = true;
    if (Object.keys(kept).length === 0) delete next[taskId];
    else next[taskId] = kept;
  }
  if (changed) answeredQuestions.set(next);
  return changed;
}

/** Drops the optimistic compact line of one refused answer that named its question (and task). */
function revertAnswerByQuestionId(questionId: string, taskId = ""): boolean {
  if (questionId === "") return false;
  const answered = answeredQuestions();
  const next = { ...answered };
  let changed = false;
  for (const [id, records] of Object.entries(answered)) {
    if (taskId !== "" && id !== taskId) continue;
    if (records[questionId] === undefined) continue;
    const kept = { ...records };
    delete kept[questionId];
    changed = true;
    if (Object.keys(kept).length === 0) delete next[id];
    else next[id] = kept;
  }
  if (changed) answeredQuestions.set(next);
  return changed;
}

function clearPatchDecision(patchId: string): boolean {
  if (patchDeciding()[patchId] === undefined) return false;
  const next = { ...patchDeciding() };
  delete next[patchId];
  patchDeciding.set(next);
  return true;
}

/** Reverts only the optimistic state of the action whose post carries `requestId`. */
function revertActionByRequestId(requestId: string): boolean {
  if (requestId === "") return false;
  for (const [taskId, pending] of [...pendingContinues.entries()]) {
    if (pending !== requestId) continue;
    pendingContinues.delete(taskId);
    turning.set({ ...turning(), [taskId]: false });
    return true;
  }
  if (revertAnswerByRequestId(requestId)) return true;
  for (const [taskId, refusal] of Object.entries(refusals())) {
    if (refusal === null || refusal.requestId !== requestId) continue;
    const reverted: PendingRefusal = { ...refusal, decision: null };
    delete reverted.requestId;
    setRefusal(taskId, reverted);
    return true;
  }
  for (const [taskId, approval] of Object.entries(approvals())) {
    if (approval === null || approval.requestId !== requestId) continue;
    const reverted: Approval = { ...approval, decision: null };
    delete reverted.requestId;
    delete reverted.editedArgs;
    delete reverted.rejectReason;
    setApproval(taskId, reverted);
    return true;
  }
  for (const [patchId, row] of Object.entries(patchDeciding())) {
    if (row.requestId === requestId) return clearPatchDecision(patchId);
  }
  return false;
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

let transcriptList: ListRef | null = null;

/** Points from the end within which the reader counts as at the live edge. */
export const TRANSCRIPT_FOLLOW_GAP = 96;

/** Remembered reading position per task, read from the native list as it scrolls. */
const readingPositions = new Map<string, { index: number; offset: number }>();
const readingOffsets = new Map<string, number>();
const readingAtEnd = new Map<string, boolean>();
let scrollTaskId: string | null = null;
let measuringPosition = false;
let measureAgain = false;
let restoreTicket = 0;
export const transcriptScroll = {
  scrollTop: signal(0),
  viewport: signal(0),
};
/** New transcript entries that arrived while the reader was away from the bottom. */
export const pendingTranscriptEntries = signal(0);
/** True while the reader is scrolled away from the bottom (shows the jump affordance). */
export const transcriptAway = signal(false);
let pendingCount = 0;
let seenRowIds = new Set<string>();
let seenTask: string | null = null;
let lastRows: readonly Row[] | null = null;

function setPendingEntries(count: number): void {
  if (pendingCount === count) return;
  pendingCount = count;
  pendingTranscriptEntries.set(count);
}

function resetScrollObservation(): void {
  if (transcriptAway() !== false) transcriptAway.set(false);
  setPendingEntries(0);
}

/** The reader is at the live edge (within the follow gap of the end). */
export const isFollowingTranscript = (): boolean => !transcriptAway();

/**
 * Restores the selected task's reading position: the remembered row and offset, the remembered
 * offset, or the end on first open. Never arms follow: the native list free-scrolls from there.
 */
function restoreTranscriptPosition(): void {
  const list = transcriptList;
  const id = selectedTaskId();
  if (list === null || id === null) return;
  const atEnd = readingAtEnd.get(id);
  const measured = readingPositions.get(id);
  if (atEnd === false && !transcriptAway()) transcriptAway.set(true);
  try {
    if (atEnd === false && measured !== undefined) {
      list.scrollToIndex({ index: measured.index, viewOffset: -measured.offset, animated: false });
      return;
    }
    if (atEnd === false) {
      const offset = readingOffsets.get(id);
      if (offset !== undefined && offset > 0) {
        list.scrollToOffset({ offset, animated: false });
        return;
      }
    }
    list.scrollToEnd({ animated: false });
  } catch {
    // The list is not laid out yet; its own opening position settles it.
  }
}

/** Keeps the selected task's reading position in row coordinates, one measurement in flight. */
function rememberReadingPosition(): void {
  const list = transcriptList;
  const taskId = selectedTaskId();
  if (list === null || taskId === null) return;
  if (measuringPosition) {
    measureAgain = true;
    return;
  }
  measuringPosition = true;
  let pending: Promise<{ index: number; offset: number } | null>;
  try {
    pending = list.measureScrollPosition();
  } catch {
    measuringPosition = false;
    measureAgain = false;
    return;
  }
  void pending
    .then((position) => {
      measuringPosition = false;
      if (position !== null && selectedTaskId() === taskId) readingPositions.set(taskId, position);
      if (measureAgain) {
        measureAgain = false;
        rememberReadingPosition();
      }
    })
    .catch(() => {
      measuringPosition = false;
      measureAgain = false;
    });
}

/** Binds the transcript's native list; a remount restores where the reader was, never re-arms follow. */
export function bindTranscriptList(node: ListRef | null): void {
  transcriptList = node;
  measuringPosition = false;
  measureAgain = false;
  if (node !== null) restoreTranscriptPosition();
}

/** Records the native list's metrics: at-end state, pending clear and the task's reading position. */
export function noteTranscriptScroll(event: {
  offset: { y: number };
  contentSize: { height: number };
  size: { height: number };
}): void {
  const offset = event.offset.y;
  const contentHeight = event.contentSize.height;
  const viewport = event.size.height;
  const finiteOffset = Number.isFinite(offset);
  if (finiteOffset && transcriptScroll.scrollTop() !== offset) transcriptScroll.scrollTop.set(offset);
  if (Number.isFinite(viewport) && viewport > 0 && transcriptScroll.viewport() !== viewport) {
    transcriptScroll.viewport.set(viewport);
  }
  let atEnd: boolean | null = null;
  if (finiteOffset && Number.isFinite(contentHeight) && Number.isFinite(viewport) && viewport > 0) {
    atEnd = contentHeight - viewport - offset <= TRANSCRIPT_FOLLOW_GAP;
    if (atEnd) {
      if (transcriptAway()) transcriptAway.set(false);
      if (pendingCount !== 0) setPendingEntries(0);
    } else if (!transcriptAway()) {
      transcriptAway.set(true);
    }
  }
  const taskId = selectedTaskId();
  if (taskId !== null && finiteOffset) {
    readingOffsets.set(taskId, offset);
    if (atEnd !== null) readingAtEnd.set(taskId, atEnd);
    rememberReadingPosition();
  }
}

/** Scrolls the native list to the newest line; the jump affordance hides once the list reports the end. */
export function jumpTranscriptToEnd(): void {
  if (transcriptList === null) return;
  try {
    transcriptList.scrollToEnd({ animated: false });
  } catch {
    // No layout yet: the list's own opening position handles it.
  }
}

/** Moves the transcript by a wheel delta chained from an inner scroll at its top or bottom edge. */
export function scrollTranscriptBy(delta: number): void {
  const list = transcriptList;
  if (list === null || !Number.isFinite(delta) || delta === 0) return;
  const current = transcriptScroll.scrollTop();
  const target = Math.max(0, current + delta);
  if (target === current) return;
  // Optimistic offset so consecutive chained deltas accumulate before the async scroll echo.
  if (transcriptScroll.scrollTop() !== target) transcriptScroll.scrollTop.set(target);
  try {
    list.scrollToOffset({ offset: target, animated: false });
  } catch {
    // Ignore a list torn down between events.
  }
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

/** A queued send whose user row is already stored (steer or early refresh) is no longer pending. */
function consumePersistedPendingSends(): void {
  for (const id of [...pendingSends.keys()]) {
    const queue = pendingQueue(id);
    if (queue.length === 0) continue;
    const messages = storedMessages(id);
    const remaining: PendingSend[] = [];
    let consumed = false;
    for (const entry of queue) {
      // An identified send is consumed only by its own started, rejection or terminal error; body
      // matching is left for legacy entries posted without a requestId.
      if (entry.requestId !== "") {
        remaining.push(entry);
        continue;
      }
      const match = messages.find(
        (message) =>
          message.role === "user" &&
          message.body === entry.user &&
          sameAttachments(message.attachments, entry.attachments) &&
          !entry.knownUserIds.has(message.id),
      );
      if (match !== undefined) {
        consumed = true;
        for (const other of queue) if (other.requestId === "") other.knownUserIds.add(match.id);
        for (const other of remaining) if (other.requestId === "") other.knownUserIds.add(match.id);
      } else {
        remaining.push(entry);
      }
    }
    if (!consumed) continue;
    if (remaining.length > 0) pendingSends.set(id, remaining);
    else {
      pendingSends.delete(id);
      const task = snapshot().tasks.find((row) => row.id === id);
      if (turnMeta.get(id) === undefined && (task === undefined || task.state !== "running") && turning()[id] === true) {
        turning.set({ ...turning(), [id]: false });
      }
    }
  }
}

function settleDrafts(): void {
  const revision = snapshot().revision;
  const open = snapshot().openTask;
  const nextDrafts = { ...drafts() };
  const nextTurning = { ...turning() };
  const nextTerminal = { ...terminalTurns() };
  let draftsChanged = false;
  let turningChanged = false;
  let terminalChanged = false;
  const ids = new Set<string>([
    ...Object.keys(nextDrafts),
    ...Object.keys(nextTurning),
    ...Object.keys(liveTools()),
    ...Object.keys(liveReasoning()),
    ...Object.keys(activities()),
    ...Object.keys(pendingSends),
  ]);
  for (const id of ids) {
    const task = snapshot().tasks.find((row) => row.id === id);
    // A task with a queued send is never judged a failed save from the previous turn's revision.
    if (pendingQueue(id).length > 0) continue;
    reconcileMatchedReasoning(id);
    const notRunning = task === undefined || task.state !== "running";
    if (!notRunning) continue;
    const mark = doneAt()[id];
    const caughtUp = typeof mark === "number" && revision > mark;
    const messages = open?.id === id ? open.messages : (transcripts()[id] ?? []);
    const draft = nextDrafts[id];
    const announced = draft?.replyId ?? replyStarted()[id] ?? null;
    const userSaved =
      draft === undefined ||
      draft.user === "" ||
      messages.some(
        (message) =>
          message.role === "user" &&
          message.body === draft.user &&
          sameAttachments(message.attachments, draft.attachments),
      );
    const assistantSaved =
      draft === undefined ||
      draft.assistant === "" ||
      messages.some(
        (message) =>
          message.role === "assistant" &&
          (message.body === draft.assistant || (announced !== null && message.id === announced)),
      );
    const announcedStored =
      announced === null ||
      messages.some(
        (message) =>
          message.role === "assistant" &&
          (message.id === announced || (draft !== undefined && draft.assistant !== "" && message.body === draft.assistant)),
      );
    const bodyStored =
      draft !== undefined &&
      draft.assistant !== "" &&
      messages.some((message) => message.role === "assistant" && message.body === draft.assistant);
    const storedReplyExists = messages.some((message) => message.role === "assistant" && message.body.trim() !== "");
    const replyPersisted =
      announced !== null ? announcedStored : bodyStored || (storedReplyExists && userSaved);
    const outcomeSnap = outcomeFromSnapshot(id);
    // A terminal snapshot with the reply or outcome already persisted settles the turn even when
    // `ada.chat.done` raced with the snapshot or was lost.
    const terminalEvidence =
      caughtUp || replyPersisted || (outcomeSnap !== null && userSaved && (announced === null || announcedStored));
    if (terminalEvidence) {
      if (nextTurning[id] === true) {
        nextTurning[id] = false;
        turningChanged = true;
      }
      if ((liveTools()[id] ?? []).length > 0) setLive(id, []);
      if ((liveReasoning()[id] ?? []).length > 0) settleLiveReasoning(id, true);
      if (activities()[id] !== undefined) setActivity(id, null);
      if (nextTerminal[id] !== true) {
        nextTerminal[id] = true;
        terminalChanged = true;
      }
    } else if (nextTurning[id] !== true) {
      if ((liveTools()[id] ?? []).length > 0) setLive(id, []);
      if ((liveReasoning()[id] ?? []).length > 0) settleLiveReasoning(id, true);
      if (activities()[id] !== undefined) setActivity(id, null);
    }
    if (nextTurning[id] === true) continue;
    if (draft === undefined) continue;
    // An empty-user draft never lingers once its turn is no longer running.
    if (draft.user === "") {
      delete nextDrafts[id];
      draftsChanged = true;
      continue;
    }
    const draftTerminal = terminalEvidence || caughtUp;
    if (!userSaved && open?.id === id && draftTerminal) {
      seedComposerOnce(id, draft.user, draft.attachments ?? []);
      delete nextDrafts[id];
      draftsChanged = true;
      setLive(id, []);
    } else if (userSaved && assistantSaved && draftTerminal) {
      delete nextDrafts[id];
      draftsChanged = true;
      setLive(id, []);
    }
  }
  if (draftsChanged) drafts.set(nextDrafts);
  if (turningChanged) turning.set(nextTurning);
  if (terminalChanged) terminalTurns.set(nextTerminal);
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
  host.on<{
    taskId?: unknown;
    messageId?: unknown;
    turnId?: unknown;
    requestId?: unknown;
    maxContextTokens?: unknown;
    contextTokens?: unknown;
    compacting?: unknown;
  }>("ada.chat.started", (data) => {
    if (typeof data?.taskId !== "string" || data.taskId === "") return;
    const taskId = data.taskId;
    const messageId = typeof data.messageId === "string" && data.messageId !== "" ? data.messageId : "";
    const turnId =
      typeof data.turnId === "string" && data.turnId !== ""
        ? data.turnId
        : messageId !== ""
          ? messageId
          : "turn";
    // An identified started consumes only its matching queued send; later sends stay pending, and an
    // identity that matches none (host-initiated turn or another client's post) consumes nothing.
    // Queue position is used only when the event carries no requestId (older host).
    const startedRequestId = typeof data.requestId === "string" && data.requestId !== "" ? data.requestId : "";
    if (startedRequestId === "") takeOldestPendingSend(taskId);
    else takePendingByRequestId(taskId, startedRequestId);
    pendingContinues.delete(taskId);
    clearTerminal(taskId);
    if (messageId !== "") replyStarted.set({ ...replyStarted(), [taskId]: messageId });
    else {
      const left = { ...replyStarted() };
      delete left[taskId];
      replyStarted.set(left);
    }
    // Every turn entry point starts from a clean live draft: the prior assistant text never leaks
    // into the new turn, and a stale user line already stored is dropped.
    dropStreamText(taskId);
    const current = drafts()[taskId];
    if (current !== undefined) {
      const stored = storedMessages(taskId);
      const userSaved =
        current.user === "" ||
        stored.some(
          (message) =>
            message.role === "user" &&
            message.body === current.user &&
            sameAttachments(message.attachments, current.attachments),
        );
      if (current.user === "" || userSaved) {
        const nextDrafts = { ...drafts() };
        delete nextDrafts[taskId];
        drafts.set(nextDrafts);
      } else {
        const nextDraft: Draft = { ...current, assistant: "" };
        delete nextDraft.assistantSeq;
        if (messageId !== "") nextDraft.replyId = messageId;
        drafts.set({ ...drafts(), [taskId]: nextDraft });
      }
    }
    setLive(taskId, []);
    clearLiveReasoning(taskId);
    pendingReasoningAliases.delete(taskId);
    setActivity(taskId, null);
    clearOutcome(taskId);
    resetTurnMeta(taskId, turnId);
    clearLiveQuestions(taskId);
    turning.set({ ...turning(), [taskId]: true });
    doneAt.set({ ...doneAt(), [taskId]: null });
    // A new turn start returns the selected task to the newest line; nothing else arms follow.
    if (taskId === selectedTaskId()) jumpTranscriptToEnd();
    // A new turn starts from zero live accumulation: the previous turn's live input/output/cache/cost
    // drops, while the snapshot's last-call context stays visible until new live usage replaces it.
    const resetPatch: Partial<TaskContext> = {};
    if (finiteNumber(data.maxContextTokens)) resetPatch.maxContextTokens = data.maxContextTokens;
    if (finiteNumber(data.contextTokens)) resetPatch.contextTokens = data.contextTokens;
    if (typeof data.compacting === "boolean") resetPatch.compacting = data.compacting;
    if (Object.keys(resetPatch).length > 0) {
      liveTurnContext.set({ ...liveTurnContext(), [taskId]: resetPatch });
    } else {
      const next = { ...liveTurnContext() };
      delete next[taskId];
      liveTurnContext.set(next);
    }
  });
  host.on<{
    taskId?: unknown;
    turnId?: unknown;
    requestId?: unknown;
    contextTokens?: unknown;
    maxContextTokens?: unknown;
    inputTokens?: unknown;
    outputTokens?: unknown;
    cacheTokens?: unknown;
    costUsd?: unknown;
    costKnown?: unknown;
    compacting?: unknown;
  }>("ada.chat.usage", (data) => {
    if (typeof data?.taskId !== "string" || data.taskId === "") return;
    mergeLiveContext(data.taskId, usagePatch(data));
  });
  host.on<{ taskId?: unknown; turnId?: unknown; stepId?: unknown }>("ada.chat.step", (data) => {
    if (typeof data?.taskId !== "string" || data.taskId === "") return;
    const taskId = data.taskId;
    const stepTurnId = typeof data.turnId === "string" ? data.turnId : "";
    if (lateAfterTerminal(taskId, stepTurnId)) return;
    // A step closes the current text batch before its draft resets or its reasoning row renames.
    flushStreamText();
    const current = drafts()[taskId];
    if (current !== undefined) {
      if (current.user === "") {
        const nextDrafts = { ...drafts() };
        delete nextDrafts[taskId];
        drafts.set(nextDrafts);
      } else if (current.assistant !== "") {
        const nextDraft: Draft = { ...current, assistant: "" };
        delete nextDraft.assistantSeq;
        drafts.set({ ...drafts(), [taskId]: nextDraft });
      }
    }
    const meta = turnMeta.get(taskId) ?? {
      turnId: typeof data.turnId === "string" && data.turnId !== "" ? data.turnId : "turn",
      step: 0,
      stepKey: "0",
    };
    // The step being closed keeps its id; the next step starts again on the announced reply id,
    // which is the stored message id the final reasoning row will keep.
    const announced = replyStarted()[taskId] ?? "";
    if (announced !== "") {
      const currentId = `${announced}:reasoning`;
      const entries = liveReasoning()[taskId];
      const intermediateId = `${meta.turnId}:reasoning:${meta.stepKey}`;
      if (entries !== undefined && intermediateId !== currentId && entries.some((entry) => entry.id === currentId)) {
        liveReasoning.set({
          ...liveReasoning(),
          [taskId]: entries.map((entry) =>
            entry.id === currentId
              ? { ...entry, id: intermediateId, aliasIds: [entry.id, ...(entry.aliasIds ?? [])] }
              : entry,
          ),
        });
      }
    }
    const step = meta.step + 1;
    const stepKey = typeof data.stepId === "string" && data.stepId !== "" ? data.stepId : String(step);
    turnMeta.set(taskId, { turnId: meta.turnId, step, stepKey });
    if (turning()[taskId] !== true) turning.set({ ...turning(), [taskId]: true });
  });
  host.on<{ taskId?: unknown; text?: unknown }>("ada.chat.delta", (data) => {
    if (typeof data?.taskId !== "string" || typeof data.text !== "string" || data.text === "") return;
    if (lateAfterTerminal(data.taskId)) return;
    pendingAssistant.set(data.taskId, (pendingAssistant.get(data.taskId) ?? "") + data.text);
    scheduleStreamFlush();
    if (turning()[data.taskId] !== true) turning.set({ ...turning(), [data.taskId]: true });
  });
  host.on<{ taskId?: unknown; turnId?: unknown; stepId?: unknown; text?: unknown }>("ada.chat.reasoning", (data) => {
    if (typeof data?.taskId !== "string" || data.taskId === "") return;
    if (typeof data.text !== "string" || data.text === "") return;
    const taskId = data.taskId;
    if (lateAfterTerminal(taskId, typeof data.turnId === "string" ? data.turnId : "")) return;
    const meta = turnMeta.get(taskId) ?? {
      turnId: typeof data.turnId === "string" && data.turnId !== "" ? data.turnId : "turn",
      step: 0,
      stepKey: "0",
    };
    if (typeof data.turnId === "string" && data.turnId !== "" && meta.turnId !== data.turnId) {
      meta.turnId = data.turnId;
      meta.step = 0;
      meta.stepKey = "0";
      dropStreamText(taskId);
      liveSeq.set(taskId, 0);
      clearLiveReasoning(taskId);
    }
    const stepKey = typeof data.stepId === "string" && data.stepId !== "" ? data.stepId : meta.stepKey;
    const announced = replyStarted()[taskId] ?? "";
    const id =
      typeof data.stepId === "string" && data.stepId !== ""
        ? `${meta.turnId}:reasoning:${stepKey}`
        : announced !== ""
          ? `${announced}:reasoning`
          : `${meta.turnId}:reasoning:${stepKey}`;
    const entries = liveReasoning()[taskId] ?? [];
    const prior = entries.find((entry) => entry.id === id);
    const key = pendingReasoningKey(taskId, id);
    const queued = pendingReasoning.get(key);
    // Whitespace-only deltas with no entry create nothing: a tool-call-only step has no reasoning row.
    if (prior === undefined && queued === undefined && data.text.trim() === "") return;
    if (queued !== undefined) {
      queued.text += data.text;
    } else {
      pendingReasoning.set(key, {
        taskId,
        id,
        text: data.text,
        seq: prior?.seq ?? nextSeq(taskId),
        turnId: meta.turnId,
        ...(prior?.aliasIds !== undefined && prior.aliasIds.length > 0 ? { aliasIds: prior.aliasIds } : {}),
      });
    }
    scheduleStreamFlush();
    if (turning()[taskId] !== true) turning.set({ ...turning(), [taskId]: true });
  });
  host.on<{ taskId?: unknown; turnId?: unknown; phase?: unknown; tool?: unknown; toolCallId?: unknown; tool_call_id?: unknown }>(
    "ada.chat.activity",
    (data) => {
      if (typeof data?.taskId !== "string" || data.taskId === "") return;
      if (lateAfterTerminal(data.taskId, typeof data.turnId === "string" ? data.turnId : "")) return;
      const phase = ACTIVITY_PHASES.find((known) => known === data.phase);
      if (phase === undefined) return;
      const toolCallId =
        typeof data.toolCallId === "string" && data.toolCallId !== ""
          ? data.toolCallId
          : typeof data.tool_call_id === "string" && data.tool_call_id !== ""
            ? data.tool_call_id
            : undefined;
      setActivity(data.taskId, {
        turnId: typeof data.turnId === "string" ? data.turnId : "",
        phase,
        ...(typeof data.tool === "string" && data.tool !== "" ? { tool: data.tool } : {}),
        ...(toolCallId === undefined ? {} : { toolCallId }),
      });
      if (turning()[data.taskId] !== true) turning.set({ ...turning(), [data.taskId]: true });
    },
  );
  host.on<{
    taskId?: unknown;
    outcome?: unknown;
    turnId?: unknown;
    requestId?: unknown;
    messageId?: unknown;
    error?: unknown;
    inputTokens?: unknown;
    outputTokens?: unknown;
    costUsd?: unknown;
    costKnown?: unknown;
    cacheTokens?: unknown;
    contextTokens?: unknown;
    maxContextTokens?: unknown;
    compacting?: unknown;
    code?: unknown;
  }>("ada.chat.done", (data) => {
    if (typeof data?.taskId !== "string" || data.taskId === "") return;
    const outcome = asTurnOutcome(data.outcome);
    if (outcome !== null) setOutcome(data.taskId, outcome, typeof data.turnId === "string" ? data.turnId : "");
    // Keep the terminal readings in the live context until the snapshot catches up or a new turn starts.
    mergeLiveContext(data.taskId, {
      ...usagePatch(data),
      compacting: false,
    });
    doneAt.set({ ...doneAt(), [data.taskId]: snapshot().revision });
    setActivity(data.taskId, null);
    // The finished turn's announced reply id and turn id never classify a later turn's failure.
    const startedLeft = { ...replyStarted() };
    delete startedLeft[data.taskId];
    replyStarted.set(startedLeft);
    turnMeta.delete(data.taskId);
    // A turn end flushes its final throttled text before live rows settle into stored ones.
    flushStreamText();
    // No live draft survives the end of a turn: the next snapshot carries its stored rows.
    settleLiveReasoning(data.taskId, true);
    if ((liveTools()[data.taskId] ?? []).length > 0) setLive(data.taskId, []);
    // A queued follow-up keeps the turn in flight: its draft is not a failed save.
    const queued = pendingQueue(data.taskId).length > 0;
    if (queued) clearTerminal(data.taskId);
    else markTerminal(data.taskId);
    turning.set({ ...turning(), [data.taskId]: queued });
    pendingContinues.delete(data.taskId);
    setApproval(data.taskId, null);
    setRefusal(data.taskId, null);
    clearLiveQuestions(data.taskId);
  });
  host.on<{
    taskId?: unknown;
    tool?: unknown;
    callId?: unknown;
    tool_call_id?: unknown;
    toolCallId?: unknown;
    status?: unknown;
    summary?: unknown;
  }>(
    "ada.chat.tool",
    (data) => {
      if (typeof data?.taskId !== "string" || data.taskId === "") return;
      if (lateAfterTerminal(data.taskId)) return;
      const callId =
        typeof data.callId === "string" && data.callId !== ""
          ? data.callId
          : typeof data.tool_call_id === "string" && data.tool_call_id !== ""
            ? data.tool_call_id
            : typeof data.toolCallId === "string" && data.toolCallId !== ""
              ? data.toolCallId
              : "";
      if (callId === "") return;
      const status = normalizeToolStatus(data.status);
      if (status === "") return;
      const cards = liveTools()[data.taskId] ?? [];
      const prior = cards.find((card) => card.callId === callId);
      const card: ToolCard = {
        callId,
        name: typeof data.tool === "string" ? data.tool : (prior?.name ?? ""),
        status,
        summary: typeof data.summary === "string" ? data.summary : (prior?.summary ?? ""),
        seq: prior?.seq ?? nextSeq(data.taskId),
      };
      setLive(data.taskId, prior === undefined ? [...cards, card] : cards.map((c) => (c === prior ? card : c)));
      if (turning()[data.taskId] !== true) turning.set({ ...turning(), [data.taskId]: true });
      const waiting = approvals()[data.taskId] ?? null;
      if (status === "started" && waiting !== null && waiting.callId === callId && waiting.decision === null) {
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
  host.on<{ taskId?: unknown; questionId?: unknown; error?: unknown; requestId?: unknown }>(
    "ada.chat.question.refused",
    (data) => {
      const id = typeof data?.taskId === "string" ? data.taskId : "";
      const questionId = typeof data?.questionId === "string" ? data.questionId : "";
      const requestId = typeof data?.requestId === "string" && data.requestId.trim() !== "" ? data.requestId : "";
      const message = typeof data?.error === "string" && data.error.trim() !== "" ? data.error : t("chatFailed");
      // A refused answer is non-fatal: the turn keeps running, live questions stay, and the pending
      // card remains answerable with the refusal on it; only the optimistic compact line is dropped.
      if (questionId === "") {
        if (requestId !== "") revertAnswerByRequestId(requestId);
        chatError.set({ taskId: id, message });
        return;
      }
      setQuestionError(questionId, message);
      if (requestId !== "" && revertAnswerByRequestId(requestId)) return;
      revertAnswerByQuestionId(questionId, id);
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
  host.on<{
    taskId?: unknown;
    error?: unknown;
    outcome?: unknown;
    turnId?: unknown;
    requestId?: unknown;
    abandonedRequestIds?: unknown;
    messageId?: unknown;
    inputTokens?: unknown;
    outputTokens?: unknown;
    costUsd?: unknown;
    costKnown?: unknown;
    cacheTokens?: unknown;
    contextTokens?: unknown;
    maxContextTokens?: unknown;
    compacting?: unknown;
    code?: unknown;
  }>("ada.chat.error", (data) => {
    const id = typeof data?.taskId === "string" ? data.taskId : "";
    const message = typeof data?.error === "string" ? data.error : t("chatFailed");
    chatError.set({ taskId: id, message });
    const outcome = asTurnOutcome(data.outcome);
    const turnId = typeof data.turnId === "string" && data.turnId !== "" ? data.turnId : "";
    const requestId = typeof data?.requestId === "string" && data.requestId.trim() !== "" ? data.requestId : "";
    // Only an error carrying the terminal marker (`outcome` + `turnId`) ends the turn; task-scoped
    // rejections during a running turn (follow-up, question answer, refusal answer) leave it live.
    if (outcome === null || turnId === "") {
      if (id === "" && requestId === "") {
        revertAnswers("");
        return;
      }
      // Identity-bearing rejection: consume or revert only the send or action it names.
      if (requestId !== "") {
        const matched = takePendingByRequestId(id, requestId);
        if (matched !== undefined) {
          if (matched.newest) {
            const nextDrafts = { ...drafts() };
            if (matched.entry.prior === undefined) delete nextDrafts[matched.taskId];
            else nextDrafts[matched.taskId] = matched.entry.prior;
            drafts.set(nextDrafts);
          }
          seedComposerOnce(matched.taskId, matched.entry.user, matched.entry.attachments);
        } else {
          revertActionByRequestId(requestId);
        }
        return;
      }
      if (id === "") {
        revertAnswers("");
        return;
      }
      // Older host fallback: a cross-action rejection never consumes a queued follow-up; only this
      // send's own queue validation error restores its text and reverts its optimistic draft.
      if (isSendValidationRejection(message)) {
        const queue = pendingQueue(id);
        const index = queue.length - 1;
        const failed = index >= 0 ? removePendingAt(id, index) : undefined;
        if (failed !== undefined) {
          const nextDrafts = { ...drafts() };
          if (failed.prior === undefined) delete nextDrafts[id];
          else nextDrafts[id] = failed.prior;
          drafts.set(nextDrafts);
          seedComposerOnce(id, failed.user, failed.attachments);
        }
      }
      const refusal = refusals()[id] ?? null;
      if (refusal !== null && refusal.decision !== null) setRefusal(id, { ...refusal, decision: null });
      // A question whose answer the host refused is open again; one it took is gone from the snapshot.
      revertAnswers(id);
      return;
    }
    // Terminal error: abandon the turn's queue and its optimistic draft, restoring every unsent text
    // once in FIFO order. Older hosts without identities flush and restore the same way.
    flushStreamText();
    const removedSends = [...pendingQueue(id)];
    pendingSends.delete(id);
    const draft = drafts()[id];
    const restore: { text: string; attachments: PendingAttachment[] }[] = [];
    for (const entry of removedSends) {
      if (entry.user.trim() !== "" || entry.attachments.length > 0) {
        restore.push({ text: entry.user, attachments: entry.attachments });
      }
    }
    if (draft !== undefined && draft.user.trim() !== "") {
      const draftAttachments = draft.attachments ?? [];
      const inRemoved = removedSends.some((entry) => entry.user === draft.user);
      const userSaved = storedMessages(id).some(
        (row) => row.role === "user" && row.body === draft.user && sameAttachments(row.attachments, draftAttachments),
      );
      if (!inRemoved && !userSaved) restore.push({ text: draft.user, attachments: draftAttachments });
    }
    const restoreText = restore
      .map((entry) => entry.text)
      .filter((text) => text.trim() !== "")
      .join("\n\n");
    const restoreAttachments = mergePendingAttachments(...restore.map((entry) => entry.attachments));
    if (draft !== undefined) {
      const nextDrafts = { ...drafts() };
      delete nextDrafts[id];
      drafts.set(nextDrafts);
    }
    if (restoreText !== "" || restoreAttachments.length > 0) seedComposerOnce(id, restoreText, restoreAttachments);
    setOutcome(id, outcome, turnId);
    // A failed or cancelled turn keeps the last usage numbers it reported, and its indicator clears.
    mergeLiveContext(id, {
      ...usagePatch(data),
      compacting: false,
    });
    setActivity(id, null);
    // A cancelled or failed turn keeps no live draft: stored rows are all that remain.
    settleLiveReasoning(id, true);
    if ((liveTools()[id] ?? []).length > 0) setLive(id, []);
    const startedLeft = { ...replyStarted() };
    delete startedLeft[id];
    replyStarted.set(startedLeft);
    turnMeta.delete(id);
    pendingContinues.delete(id);
    markTerminal(id);
    turning.set({ ...turning(), [id]: false });
    doneAt.set({ ...doneAt(), [id]: snapshot().revision });
    setApproval(id, null);
    setRefusal(id, null);
    clearLiveQuestions(id);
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
  cleanup(() => {
    clearStreamTimers();
  });
  effect(() => {
    // Track only the snapshot revision. The helpers below read and write several signals; doing
    // that untracked avoids an effect that keeps changing what it reads.
    snapshot().revision;
    untracked(() => {
      rememberOpen();
      consumePersistedPendingSends();
      // Pending throttled text is published before any settle, so no partial draft survives a snapshot.
      flushStreamText();
      settleDrafts();
    });
  });
  effect(() => {
    const id = selectedTaskId();
    const rows = conversation();
    if (id !== scrollTaskId) {
      scrollTaskId = id;
      // A task switch flushes pending live text once and restores the task's own reading position.
      untracked(() => {
        flushStreamText();
        resetScrollObservation();
      });
      seenTask = id;
      seenRowIds = new Set(rows.map((row) => row.id));
      lastRows = rows;
      const ticket = ++restoreTicket;
      queueMicrotask(() => {
        if (ticket !== restoreTicket || selectedTaskId() !== id) return;
        restoreTranscriptPosition();
      });
      return;
    }
    if (seenTask !== id) {
      seenTask = id;
      seenRowIds = new Set(rows.map((row) => row.id));
      lastRows = rows;
      untracked(() => resetScrollObservation());
      return;
    }
    if (rows === lastRows) return;
    lastRows = rows;
    let added = 0;
    for (const row of rows) {
      if (seenRowIds.has(row.id)) continue;
      seenRowIds.add(row.id);
      added += 1;
    }
    // New rows while the reader is away only count as pending: the native list keeps the
    // visible content fixed, and no scroll command runs.
    if (added > 0 && untracked(() => transcriptAway())) setPendingEntries(pendingCount + added);
  });
}
