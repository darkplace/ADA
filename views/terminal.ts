import { host, signal } from "nsh";
import type { TerminalRef } from "nsh/base";
import { emptyAnsi, feed, plainText, MAX_LINES, type AnsiState, type Span } from "./ansi";
export { MAX_LINES } from "./ansi";

/** What the Terminal panel knows about one tab's shell. The shell itself lives in the app. */
export interface TerminalState {
  /** Visible text of the ANSI buffer limited to MAX_LINES. */
  output: string;
  ansi: AnsiState;
  spans: Span[][];
  /** Last bytes of the stream, bounded to rehydrate the tab on mount or switch. */
  raw: string;
  running: boolean;
  /** Persists across mounts to avoid repeating the automatic start, even if it fails. */
  attempted: boolean;
  /** The shell's pid, set by `ada.terminal.started`; events of any other session are stale. */
  session: number | null;
  cwd: string;
  /** The shell's path, from `ada.terminal.started`; its file name is the footer's title, as the legacy `info.title`. */
  shell: string;
  /** `undefined` before any shell ran, `null` when it was killed, else its exit code. */
  exit: number | null | undefined;
  error: string | null;
}

export interface TerminalTab {
  id: string;
  title: string;
}

const EMPTY: TerminalState = { output: "", ansi: emptyAnsi(), spans: [[]], raw: "", running: false, attempted: false, session: null, cwd: "", shell: "", exit: undefined, error: null };

export const terminals = signal<Record<string, TerminalState>>({});
export const terminalOf = (id: string): TerminalState => terminals()[id] ?? EMPTY;

const FIRST_TAB: TerminalTab = { id: "dock", title: "1" };
/** The tabs kept in memory while the app lives. The first tab keeps id `dock` for events/tests. */
export const terminalTabs = signal<TerminalTab[]>([FIRST_TAB]);
export const activeTerminal = signal<string>(FIRST_TAB.id);
let nextTabId = 2;
let nextTabTitle = 2;

function newTab(): TerminalTab {
  const id = `term-${nextTabId++}`;
  return { id, title: String(nextTabTitle++) };
}

const MAX_PENDING_CHUNKS = 256;
/** Tail of the raw stream kept per tab to replay it into the native terminal (~512 KiB). */
const MAX_RAW_CHARS = 512 * 1024;
const termRefs = new Map<string, TerminalRef>();
const pendingChunks = new Map<string, string[]>();

function boundRaw(raw: string): string {
  if (raw.length <= MAX_RAW_CHARS) return raw;
  const tail = raw.slice(raw.length - MAX_RAW_CHARS);
  const newline = tail.indexOf("\n");
  return newline >= 0 ? tail.slice(newline + 1) : tail;
}

/** Registers or clears the mounted `<Terminal>` imperative ref and replays the tab's raw tail. */
export function registerTerminalRef(taskId: string, ref: TerminalRef | null): void {
  if (ref === null) {
    termRefs.delete(taskId);
    return;
  }
  termRefs.set(taskId, ref);
  ref.reset();
  const raw = terminalOf(taskId).raw;
  if (raw !== "") ref.write(raw);
  // `raw` already holds every queued chunk; discard the queue so nothing is written twice.
  pendingChunks.delete(taskId);
}

function patch(id: string, change: Partial<TerminalState>): void {
  terminals.set({ ...terminals(), [id]: { ...terminalOf(id), ...change } });
}

function removeTerminal(id: string): void {
  pendingChunks.delete(id);
  termRefs.delete(id);
  const next = { ...terminals() };
  delete next[id];
  terminals.set(next);
}

/** Compatibility for plain-text consumers; the real stream keeps the ANSI state. */
export function appendOutput(previous: string, chunk: string): string {
  return plainText(feed(feed(emptyAnsi(), previous), chunk));
}

export function startTerminal(taskId: string): void {
  if (terminalOf(taskId).running) return;
  patch(taskId, { running: true, attempted: true, error: null, exit: undefined, session: null });
  host.post("ada.terminal.start", { taskId });
}

export function stopTerminal(taskId: string): void {
  if (!terminalOf(taskId).running) return;
  host.post("ada.terminal.stop", { taskId });
}

/** Adds a new tab, makes it active and starts its shell. */
export function addTerminalTab(): string {
  const tab = newTab();
  terminalTabs.set([...terminalTabs(), tab]);
  activeTerminal.set(tab.id);
  startTerminal(tab.id);
  return tab.id;
}

export function selectTerminalTab(id: string): void {
  if (id === activeTerminal()) return;
  if (!terminalTabs().some((tab) => tab.id === id)) return;
  activeTerminal.set(id);
}

/** Stops the tab's shell, forgets its state and picks a neighbour (or a fresh empty tab). */
export function closeTerminalTab(id: string): void {
  const list = terminalTabs();
  const at = list.findIndex((tab) => tab.id === id);
  if (at < 0) return;
  stopTerminal(id);
  removeTerminal(id);
  let rest = list.filter((tab) => tab.id !== id);
  let next = activeTerminal();
  if (rest.length === 0) {
    const fresh = newTab();
    rest = [fresh];
    next = fresh.id;
  } else if (id === next) {
    next = rest[Math.min(at, rest.length - 1)]!.id;
  }
  terminalTabs.set(rest);
  activeTerminal.set(next);
}

/** Sends `data` to the shell. Returns false when there is none to receive it. */
export function sendTerminal(taskId: string, data: string): boolean {
  if (!terminalOf(taskId).running || data === "") return false;
  host.post("ada.terminal.input", { taskId, data });
  return true;
}

export function resizeTerminal(taskId: string, cols: number, rows: number): void {
  if (cols <= 0 || rows <= 0) return;
  try {
    host.post("ada.terminal.resize", { taskId, cols, rows });
  } catch {
    // No host: ignore resize.
  }
}

export function clearTerminal(taskId: string): void {
  pendingChunks.delete(taskId);
  termRefs.get(taskId)?.reset();
  const ansi = emptyAnsi();
  patch(taskId, { output: "", ansi, spans: ansi.lines, raw: "" });
  try {
    host.post("ada.terminal.clear", { taskId });
  } catch {
    // No host: screen cleared locally.
  }
}

export function restartTerminal(taskId: string): void {
  pendingChunks.delete(taskId);
  termRefs.get(taskId)?.reset();
  if (terminalOf(taskId).running) {
    host.post("ada.terminal.stop", { taskId });
  }
  patch(taskId, { raw: "", running: true, attempted: true, session: null, error: null, exit: undefined });
  host.post("ada.terminal.start", { taskId });
}

const text = (value: unknown): string | null => (typeof value === "string" ? value : null);

/** Host events of the shells, filtered by tab id and session. Hiding the panel never stops them. */
export function connectTerminal(): void {
  host.on<{ taskId?: unknown; session?: unknown; cwd?: unknown; shell?: unknown }>("ada.terminal.started", (data) => {
    const id = text(data?.taskId);
    if (id === null || typeof data.session !== "number") return;
    patch(id, { running: true, session: data.session, cwd: text(data.cwd) ?? "", shell: text(data.shell) ?? "" });
  });
  host.on<{ taskId?: unknown; session?: unknown; data?: unknown }>("ada.terminal.data", (data) => {
    const id = text(data?.taskId);
    const chunk = text(data?.data);
    if (id === null || chunk === null || data.session !== terminalOf(id).session) return;
    patch(id, { raw: boundRaw(terminalOf(id).raw + chunk) });
    const ref = termRefs.get(id);
    if (ref !== undefined) {
      ref.write(chunk);
      return;
    }
    const queue = pendingChunks.get(id) ?? [];
    queue.push(chunk);
    if (queue.length > MAX_PENDING_CHUNKS) queue.shift();
    pendingChunks.set(id, queue);
  });
  host.on<{ taskId?: unknown; session?: unknown; code?: unknown }>("ada.terminal.exit", (data) => {
    const id = text(data?.taskId);
    if (id === null || data.session !== terminalOf(id).session) return;
    patch(id, { running: false, session: null, exit: typeof data.code === "number" ? data.code : null });
  });
  host.on<{ taskId?: unknown; error?: unknown }>("ada.terminal.error", (data) => {
    const id = text(data?.taskId);
    if (id === null) return;
    patch(id, { running: terminalOf(id).session !== null, error: text(data?.error) ?? "" });
  });
}
