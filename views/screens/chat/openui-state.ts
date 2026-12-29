/*
  The state an OpenUI message's own controls keep, and the posts they make.

  A form's values belong to the message that drew it (`ada.chat.context.set`, answered by
  `ada.chat.context`), so they come back when the transcript is read again. A `Query` asks the
  shell for its data (`ada.chat.view.tool`, answered by `ada.chat.view.tool.result`), one request
  per statement, and the answer is bound to the message that asked by its own `requestId`. A link
  opens through `ada.shell.openUrl`, whose failure arrives as `ada.shell.opened`.

  Nothing here is stored in a view: the shell owns the row, and this module only remembers what it
  has already asked so a re-render never posts twice.
*/
import { host, signal } from "nsh";
import { chatError } from "../../chat";
import { t } from "../../store";

/** What a `Query` statement holds: its answer, or the reason there is none. */
export interface OpenUIQueryState {
  status: "ok" | "error";
  output?: unknown;
  error?: string;
}

/** A link the shell could not open: the url that was asked for, and why it did not open. */
export interface OpenUILinkFailure {
  url: string;
  text: string;
}

/** A form state saved locally, still waiting for its row to be stored. */
interface PendingContext {
  taskId: string;
  messageId: string;
  context: Record<string, unknown>;
  retried: boolean;
}

const SEP = "\u001f";

/** The state of one message's controls, saved here before the snapshot carries it. */
const contexts = signal<Record<string, Record<string, unknown>>>({});
/** What each `Query` of each message holds, by `${taskId}/${messageId}/${statement}`. */
const queries = signal<Record<string, OpenUIQueryState>>({});
/** The failure of the last link a message opened; a view shows it under that link. */
export const linkFailure = signal<OpenUILinkFailure | null>(null);

const contextKey = (taskId: string, messageId: string): string => `${taskId}${SEP}${messageId}`;
const queryKey = (taskId: string, messageId: string, name: string): string => `${contextKey(taskId, messageId)}${SEP}${name}`;

/** The requestId a post is in flight under, and the query key it will fill. */
const inflight = new Map<string, string>();
/** The queries already asked, so a re-render posts nothing twice. */
const asked = new Set<string>();
/** A context the host refused because its row is not stored yet, to send once more at `done`. */
const pending = new Map<string, PendingContext>();
let requests = 0;

/** The whole state of a message's controls: what this session saved, else what the snapshot carries. */
function messageContext(
  taskId: string,
  messageId: string,
  stored: Record<string, unknown> | undefined,
): Record<string, unknown> {
  return contexts()[contextKey(taskId, messageId)] ?? stored ?? {};
}

/** A message's form values, by field name: what the person left in the form, else its first value. */
export function formValues(
  taskId: string,
  messageId: string,
  stored: Record<string, unknown> | undefined,
): Record<string, string> {
  const state = messageContext(taskId, messageId, stored).formState;
  if (state === null || typeof state !== "object" || Array.isArray(state)) return {};
  const values: Record<string, string> = {};
  for (const [field, value] of Object.entries(state)) {
    if (typeof value === "string") values[field] = value;
    else if (typeof value === "number") values[field] = String(value);
  }
  return values;
}

function postContext(taskId: string, messageId: string, context: Record<string, unknown>): void {
  try {
    host.post("ada.chat.context.set", { taskId, messageId, context });
  } catch {
    // The bridge is not attached yet; the value is already here, so the form keeps it.
  }
}

/** Stores one field of a form, for good: the message's context is saved as the whole state. */
export function setField(
  taskId: string,
  messageId: string,
  stored: Record<string, unknown> | undefined,
  field: string,
  value: string,
): void {
  const base = messageContext(taskId, messageId, stored);
  const values = { ...formValues(taskId, messageId, stored), [field]: value };
  const context = { ...base, formState: values };
  contexts.set({ ...contexts(), [contextKey(taskId, messageId)]: context });
  pending.set(contextKey(taskId, messageId), { taskId, messageId, context, retried: false });
  postContext(taskId, messageId, context);
}

/** What a `Query` statement of that message holds now, or null while its answer travels. */
export function queryState(taskId: string, messageId: string, name: string): OpenUIQueryState | null {
  return queries()[queryKey(taskId, messageId, name)] ?? null;
}

/**
 * Asks the shell for the tools a program names, once each per message. A statement the shell
 * cannot answer stays unanswered: the block waits and, on the answer, follows or falls back.
 */
export function ensureQueries(taskId: string, messageId: string, plans: readonly { name: string; tool: string }[]): void {
  for (const plan of plans) {
    const key = queryKey(taskId, messageId, plan.name);
    if (asked.has(key)) continue;
    asked.add(key);
    requests += 1;
    const requestId = `openui-${requests}`;
    inflight.set(requestId, key);
    try {
      host.post("ada.chat.view.tool", { taskId, messageId, requestId, tool: plan.tool });
    } catch {
      // No bridge: the query is answered as failed so the block falls back instead of waiting.
      inflight.delete(requestId);
      queries.set({ ...queries(), [key]: { status: "error", error: "" } });
    }
  }
}

/** Opens a link with the system's browser; `ada.shell.opened` says whether it reached one. */
export function openLink(url: string): void {
  linkFailure.set(null);
  try {
    host.post("ada.shell.openUrl", { url });
  } catch {
    linkFailure.set({ url, text: t("work.error") });
  }
}

/** The failure of this url's link, when the shell could not open it. */
export function linkFailureFor(url: string): string | null {
  const failure = linkFailure();
  return failure !== null && failure.url === url ? failure.text : null;
}

/** Host events that answer the posts above. Call once from the root. */
export function connectOpenUI(): void {
  host.on<{ ok?: unknown; taskId?: unknown; messageId?: unknown; error?: unknown }>("ada.chat.context", (data) => {
    if (typeof data?.taskId !== "string" || typeof data.messageId !== "string") return;
    const key = contextKey(data.taskId, data.messageId);
    if (data.ok === true) {
      pending.delete(key);
      return;
    }
    const error = typeof data.error === "string" ? data.error : "";
    // The reply is still streaming: its row appears at `done`, and the state is sent once more.
    if (error.includes("not stored")) return;
    pending.delete(key);
    // Any other refusal is shown where the chat shows a failed write.
    if (error !== "") chatError.set({ taskId: data.taskId, message: error });
  });
  host.on<{ ok?: unknown; requestId?: unknown; output?: unknown; error?: unknown }>("ada.chat.view.tool.result", (data) => {
    if (typeof data?.requestId !== "string") return;
    const key = inflight.get(data.requestId);
    if (key === undefined) return;
    inflight.delete(data.requestId);
    const state: OpenUIQueryState =
      data.ok === true
        ? { status: "ok", output: data.output }
        : { status: "error", error: typeof data.error === "string" ? data.error : "" };
    queries.set({ ...queries(), [key]: state });
  });
  host.on<{ action?: unknown; ok?: unknown; url?: unknown; error?: unknown }>("ada.shell.opened", (data) => {
    if (data?.ok !== false || data.action !== "ada.shell.openUrl") return;
    const url = typeof data.url === "string" ? data.url : "";
    const reason = typeof data.error === "string" && data.error !== "" ? data.error : t("work.error");
    linkFailure.set({ url, text: reason });
  });
  host.on<{ taskId?: unknown }>("ada.chat.done", (data) => {
    if (typeof data?.taskId !== "string") return;
    // Once, and only for a row that is stored by now: the reply that was streaming has landed.
    for (const [key, waiting] of pending) {
      if (waiting.taskId !== data.taskId || waiting.retried) continue;
      waiting.retried = true;
      postContext(waiting.taskId, waiting.messageId, waiting.context);
      pending.set(key, waiting);
    }
  });
}

