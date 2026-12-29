// Background errands of the active project. The shell owns the processes under
// `<project>/.ada/encargos/<id>/`; this panel lists them, drives their lifecycle with the
// request/event commands (`ada.errand.*`) and tails their log incrementally by byte offset.
import { Clipboard, Scroll, Text, View, cleanup, effect, host, signal, untracked, type ScrollRef } from "nsh";
import { Input, Select, type SelectEntry } from "nsh/base";
import { currentProject } from "../../chat";
import { GLYPH_SIZE } from "../../glyph";
import { onPanelLeave, panelState } from "../../panels";
import { t } from "../../store";
import type {
  ErrandChangedEvent,
  ErrandListReply,
  ErrandLogReply,
  ErrandReply,
  ErrandRestart,
  ErrandStatus,
  ErrandView,
} from "../../types";
import { SelectTrigger, selectItem, selectPopup } from "../../ui/inputs";
import { ActionButton, DISABLED, FOCUS, IconButton, clip, fullTip, round } from "../../ui/kit";
import { Badge, EmptyState, ErrorBanner, SectionCard } from "../../ui/surfaces";

const COMMAND_NAMES = ["list", "save", "start", "stop", "restart", "delete", "log"] as const;
const LOG_POLL_MS = 1000;
const REQUEST_TIMEOUT_MS = 10_000;
const RESTART_VALUES: ErrandRestart[] = ["never", "on-failure", "always"];

type FormFields = { title?: boolean; command?: boolean; interval?: boolean };

interface LogState {
  text: string;
  offset: number;
  size: number;
  truncated: boolean;
  running: boolean;
  loading: boolean;
  error: string | null;
}

interface Pending {
  resolve: (reply: unknown) => void;
  reject: (error: Error) => void;
  timer: ReturnType<typeof setTimeout>;
}

const errands = signal<ErrandView[]>([]);
const loading = signal(false);
const listError = signal<string | null>(null);
const actionError = signal<string | null>(null);
const formOpen = signal(false);
const editingId = signal<string | null>(null);
const formTitle = signal("");
const formCommand = signal("");
const formRestart = signal<ErrandRestart>("never");
const formInterval = signal("");
const formError = signal<string | null>(null);
const formFields = signal<FormFields>({});
const saving = signal(false);
const busy = signal<Record<string, boolean>>({});
const confirmDelete = signal<string | null>(null);
const logId = signal<string | null>(null);
const logs = signal<Record<string, LogState>>({});
const copiedId = signal<string | null>(null);

const pending = new Map<number, Pending>();
let nextRequestId = 1;
let loadedFor: string | null = null;
let listSeq = 0;
let logTimer: ReturnType<typeof setTimeout> | null = null;
let logTimerDue = 0;
let logLastAt = 0;
let logSeq = 0;
let logScroll: ScrollRef | null = null;
let logAtBottom = true;
let lastLogLength = 0;
let lastLogId: string | null = null;
let copiedTimer: ReturnType<typeof setTimeout> | null = null;

const emptyLog = (loadingNow = false): LogState => ({
  text: "",
  offset: 0,
  size: 0,
  truncated: false,
  running: false,
  loading: loadingNow,
  error: null,
});

const messageOf = (error: unknown): string =>
  error instanceof Error && error.message !== "" ? error.message : typeof error === "string" && error !== "" ? error : t("errands.error");

const asRecord = (value: unknown): Record<string, unknown> | null =>
  value !== null && typeof value === "object" && !Array.isArray(value) ? (value as Record<string, unknown>) : null;
const asString = (value: unknown): string => (typeof value === "string" ? value : "");
const asNumber = (value: unknown): number | null =>
  typeof value === "number" && Number.isFinite(value) ? value : null;

function normalizeErrand(raw: unknown): ErrandView | null {
  const row = asRecord(raw);
  if (row === null) return null;
  const id = asString(row.id);
  if (id === "") return null;
  const restartRaw = asString(row.restart);
  const restart: ErrandRestart = restartRaw === "always" ? "always" : restartRaw === "on-failure" ? "on-failure" : "never";
  const statusRaw = asString(row.status);
  const status: ErrandStatus = statusRaw === "running" ? "running" : statusRaw === "failed" ? "failed" : "stopped";
  return {
    id,
    title: asString(row.title),
    command: asString(row.command),
    cwd: asString(row.cwd),
    restart,
    everySeconds: asNumber(row.everySeconds),
    createdAt: asNumber(row.createdAt) ?? 0,
    updatedAt: asNumber(row.updatedAt) ?? 0,
    runs: asNumber(row.runs) ?? 0,
    pid: asNumber(row.pid),
    processStart: typeof row.processStart === "string" ? row.processStart : null,
    startedAt: asNumber(row.startedAt),
    lastExit: asNumber(row.lastExit),
    lastExitAt: asNumber(row.lastExitAt),
    status,
    logPath: asString(row.logPath),
  };
}

function upsertErrand(next: ErrandView): void {
  const list = errands();
  const exists = list.some((row) => row.id === next.id);
  errands.set(exists ? list.map((row) => (row.id === next.id ? next : row)) : [...list, next]);
}

function request<T>(name: string, payload: Record<string, unknown>): Promise<T> {
  const requestId = nextRequestId++;
  return new Promise<T>((resolve, reject) => {
    const timer = setTimeout(() => {
      if (pending.delete(requestId)) reject(new Error(t("errands.error")));
    }, REQUEST_TIMEOUT_MS);
    pending.set(requestId, { resolve: (reply) => resolve(reply as T), reject, timer });
    try {
      host.post(name, { requestId, ...payload });
    } catch {
      clearTimeout(timer);
      pending.delete(requestId);
      reject(new Error(t("errands.error")));
    }
  });
}

function stopLogTimer(): void {
  if (logTimer !== null) {
    clearTimeout(logTimer);
    logTimer = null;
  }
  logTimerDue = 0;
}

function resetState(): void {
  stopLogTimer();
  logId.set(null);
  logs.set({});
  errands.set([]);
  loading.set(false);
  listError.set(null);
  actionError.set(null);
  confirmDelete.set(null);
  formOpen.set(false);
  editingId.set(null);
  formTitle.set("");
  formCommand.set("");
  formRestart.set("never");
  formInterval.set("");
  formError.set(null);
  formFields.set({});
  saving.set(false);
  busy.set({});
  copiedId.set(null);
  if (copiedTimer !== null) {
    clearTimeout(copiedTimer);
    copiedTimer = null;
  }
  logScroll = null;
  logAtBottom = true;
  lastLogLength = 0;
  lastLogId = null;
}

async function loadList(projectId: string, silent: boolean): Promise<void> {
  if (projectId === "") return;
  const seq = ++listSeq;
  if (!silent) {
    loading.set(true);
    listError.set(null);
  }
  try {
    const reply = await request<ErrandListReply>("ada.errand.list", { projectId });
    if (seq !== listSeq || currentProject()?.id !== projectId) return;
    const rows = Array.isArray(reply.errands)
      ? reply.errands.map(normalizeErrand).filter((row): row is ErrandView => row !== null)
      : [];
    errands.set(rows);
    listError.set(null);
  } catch (error) {
    if (seq === listSeq && currentProject()?.id === projectId && !silent) listError.set(messageOf(error));
  } finally {
    if (seq === listSeq && currentProject()?.id === projectId) loading.set(false);
  }
}

function enterProject(projectId: string): void {
  listSeq += 1;
  resetState();
  if (projectId === "") return;
  void loadList(projectId, false);
}

function scheduleLog(delay: number): void {
  const id = logId();
  if (id === null || panelState().active !== "errands" || currentProject() === null) return;
  const wait = Math.max(0, delay);
  const due = Date.now() + wait;
  if (logTimer !== null && logTimerDue <= due) return;
  if (logTimer !== null) clearTimeout(logTimer);
  logTimerDue = due;
  logTimer = setTimeout(() => {
    logTimer = null;
    logTimerDue = 0;
    if (logId() !== id || panelState().active !== "errands") return;
    void fetchLog(id, false);
  }, wait);
}

function refreshLogSoon(id: string): void {
  if (logId() !== id || panelState().active !== "errands" || logTimer !== null) return;
  const elapsed = logLastAt === 0 ? LOG_POLL_MS : Date.now() - logLastAt;
  scheduleLog(Math.max(0, LOG_POLL_MS - elapsed));
}

function utf8Bytes(text: string): number {
  let bytes = 0;
  for (let index = 0; index < text.length; index++) {
    const code = text.charCodeAt(index);
    if (code < 0x80) bytes += 1;
    else if (code < 0x800) bytes += 2;
    else if (code >= 0xd800 && code <= 0xdbff) {
      bytes += 4;
      index += 1;
    } else bytes += 3;
  }
  return bytes;
}

async function fetchLog(id: string, reset: boolean): Promise<void> {
  const project = currentProject();
  if (project === null) return;
  const existing = logs()[id] ?? emptyLog();
  const offset = reset ? 0 : existing.offset;
  if (reset) logs.set({ ...logs(), [id]: emptyLog(true) });
  const seq = ++logSeq;
  logLastAt = Date.now();
  try {
    const reply = await request<ErrandLogReply>("ada.errand.log", { projectId: project.id, id, offset });
    if (seq !== logSeq || logId() !== id || currentProject()?.id !== project.id) return;
    const prev = logs()[id] ?? emptyLog();
    const baseText = reset ? "" : prev.text;
    const baseOffset = reset ? 0 : prev.offset;
    const baseSize = reset ? 0 : prev.size;
    const text = typeof reply.text === "string" ? reply.text : "";
    const reported = typeof reply.offset === "number" && Number.isFinite(reply.offset) ? reply.offset : null;
    const nextOffset = reported !== null && reported > baseOffset ? reported : text === "" ? baseOffset : baseOffset + utf8Bytes(text);
    const next: LogState = {
      text: baseText + text,
      offset: nextOffset,
      size: asNumber(reply.size) ?? baseSize,
      truncated: reply.truncated === true || prev.truncated,
      running: reply.running === true,
      loading: false,
      error: null,
    };
    logs.set({ ...logs(), [id]: next });
    const hasMore = next.running || next.size > next.offset;
    if (logId() === id && panelState().active === "errands" && hasMore) scheduleLog(LOG_POLL_MS);
  } catch (error) {
    if (seq !== logSeq || logId() !== id) return;
    const prev = logs()[id] ?? emptyLog();
    logs.set({ ...logs(), [id]: { ...prev, loading: false, error: messageOf(error) } });
  }
}

function logPathOf(errand: ErrandView): string {
  if (errand.logPath !== "") return errand.logPath;
  const folder = errand.cwd !== "" ? errand.cwd : (currentProject()?.folder ?? "");
  if (folder === "") return "";
  return `${folder.replace(/[\\/]+$/, "")}/.ada/encargos/${errand.id}/output.log`;
}

function openNew(): void {
  editingId.set(null);
  formTitle.set("");
  formCommand.set("");
  formRestart.set("never");
  formInterval.set("");
  formError.set(null);
  formFields.set({});
  confirmDelete.set(null);
  actionError.set(null);
  formOpen.set(true);
}

function openEdit(errand: ErrandView): void {
  editingId.set(errand.id);
  formTitle.set(errand.title);
  formCommand.set(errand.command);
  formRestart.set(errand.restart);
  formInterval.set(errand.everySeconds === null ? "" : String(errand.everySeconds));
  formError.set(null);
  formFields.set({});
  confirmDelete.set(null);
  actionError.set(null);
  formOpen.set(true);
}

function closeForm(): void {
  formOpen.set(false);
  editingId.set(null);
  formError.set(null);
  formFields.set({});
  saving.set(false);
}

async function saveForm(): Promise<void> {
  const project = currentProject();
  if (project === null || saving()) return;
  const title = formTitle().trim();
  const command = formCommand().trim();
  const rawInterval = formInterval().trim();
  const fields: FormFields = {};
  let problem: string | null = null;
  if (title === "" || title.length > 80) {
    fields.title = true;
    problem ??= t("errands.validation.title");
  }
  if (command === "" || command.length > 65536) {
    fields.command = true;
    problem ??= t("errands.validation.command");
  }
  let everySeconds: number | null = null;
  if (rawInterval !== "") {
    const value = Number(rawInterval);
    if (!/^\d+$/.test(rawInterval) || !Number.isInteger(value) || value < 1 || value > 86400) {
      fields.interval = true;
      problem ??= t("errands.validation.interval");
    } else {
      everySeconds = value;
    }
  }
  formFields.set(fields);
  if (problem !== null) {
    formError.set(problem);
    return;
  }
  formError.set(null);
  saving.set(true);
  const projectId = project.id;
  const editId = editingId();
  try {
    const reply = await request<ErrandReply>("ada.errand.save", {
      projectId,
      ...(editId === null ? {} : { id: editId }),
      title,
      command,
      restart: formRestart(),
      everySeconds,
    });
    if (currentProject()?.id !== projectId) return;
    const saved = normalizeErrand((reply as { errand?: unknown }).errand);
    if (saved !== null) upsertErrand(saved);
    else void loadList(projectId, true);
    closeForm();
  } catch (error) {
    if (currentProject()?.id === projectId) formError.set(messageOf(error));
  } finally {
    if (currentProject()?.id === projectId) saving.set(false);
  }
}

async function control(errand: ErrandView, action: "start" | "stop" | "restart" | "delete"): Promise<void> {
  const project = currentProject();
  if (project === null || busy()[errand.id] === true) return;
  const id = errand.id;
  const projectId = project.id;
  busy.set({ ...busy(), [id]: true });
  actionError.set(null);
  try {
    const reply = await request<ErrandReply>(`ada.errand.${action}`, { projectId, id });
    if (currentProject()?.id !== projectId) return;
    if (action === "delete") {
      errands.set(errands().filter((row) => row.id !== id));
      if (logId() === id) {
        stopLogTimer();
        logId.set(null);
        logScroll = null;
      }
      if (confirmDelete() === id) confirmDelete.set(null);
      if (editingId() === id) closeForm();
    } else {
      const updated = normalizeErrand((reply as { errand?: unknown }).errand);
      if (updated !== null) {
        upsertErrand(updated);
      } else {
        const current = errands().find((row) => row.id === id) ?? errand;
        upsertErrand({ ...current, status: action === "stop" ? "stopped" : "running" });
      }
      if (action === "stop") {
        const entry = logs()[id];
        if (entry !== undefined) logs.set({ ...logs(), [id]: { ...entry, running: false } });
      }
      if (logId() === id) refreshLogSoon(id);
    }
  } catch (error) {
    if (currentProject()?.id === projectId) actionError.set(messageOf(error));
  } finally {
    const next = { ...busy() };
    delete next[id];
    busy.set(next);
  }
}

function toggleLog(errand: ErrandView): void {
  if (logId() === errand.id) {
    stopLogTimer();
    logId.set(null);
    logScroll = null;
    return;
  }
  stopLogTimer();
  logSeq += 1;
  logLastAt = 0;
  logScroll = null;
  logAtBottom = true;
  lastLogLength = 0;
  lastLogId = errand.id;
  logs.set({ ...logs(), [errand.id]: emptyLog(true) });
  logId.set(errand.id);
  void fetchLog(errand.id, true);
}

async function copyLogPath(errand: ErrandView): Promise<void> {
  const path = logPathOf(errand);
  if (path === "") return;
  try {
    await Clipboard.writeText(path);
    copiedId.set(errand.id);
    if (copiedTimer !== null) clearTimeout(copiedTimer);
    copiedTimer = setTimeout(() => {
      copiedTimer = null;
      if (copiedId() === errand.id) copiedId.set(null);
    }, 1800);
  } catch {
    // Clipboard unavailable: nothing to show.
  }
}

const restartItems = (): { value: string; title: string }[] =>
  RESTART_VALUES.map((value) => ({
    value,
    title: value === "never" ? t("errands.restart.never") : value === "on-failure" ? t("errands.restart.onFailure") : t("errands.restart.always"),
  }));

const restartLabel = (value: ErrandRestart): string =>
  value === "never" ? t("errands.restart.never") : value === "on-failure" ? t("errands.restart.onFailure") : t("errands.restart.always");

const statusText = (status: ErrandStatus): string =>
  status === "running" ? t("errands.status.running") : status === "failed" ? t("errands.status.failed") : t("errands.status.stopped");

const statusTone = (status: ErrandStatus): "ok" | "bad" | "neutral" =>
  status === "running" ? "ok" : status === "failed" ? "bad" : "neutral";

const inputClass = (invalid: boolean, multiline = false): string =>
  `${multiline ? "min-h-24 py-2" : "h-9"} w-full min-w-0 border bg-input px-3 text-sm text-foreground hover:border-ring/70 ${round("control")} ${FOCUS} ${DISABLED} ${invalid ? "border-destructive" : "border-border/80"}`;

function LogViewer(props: { errand: ErrandView }) {
  const id = (): string => props.errand.id;
  const log = (): LogState => logs()[id()] ?? emptyLog();
  const path = (): string => logPathOf(props.errand);
  const lines = (): string[] => {
    const text = log().text;
    if (text === "") return [];
    const parts = text.replace(/\r\n/g, "\n").split("\n");
    if (parts.length > 1 && parts[parts.length - 1] === "") parts.pop();
    return parts;
  };
  return (
    <View class="gap-1.5 border-t border-border/60 pt-2" accessibilityLabel={`errand-log ${id()}`}>
      <View class="flex-row items-center gap-2">
        <Text class="min-w-0 flex-1 text-xs font-medium text-muted-foreground">{t("errands.log")}</Text>
        {copiedId() === id() ? <Text class="text-xs text-muted-foreground">{t("work.copied")}</Text> : null}
        <IconButton
          icon="Copy"
          label={`errand-copy-path ${id()}`}
          hint={t("errands.copyPath")}
          size={GLYPH_SIZE.section}
          disabled={path() === ""}
          onPress={() => void copyLogPath(props.errand)}
        />
      </View>
      <Scroll
        ref={(node) => {
          logScroll = node;
        }}
        onScroll={(event) => {
          if (logId() !== id()) return;
          logAtBottom = event.offset.y + event.size.height >= event.contentSize.height - 24;
        }}
        class={`h-48 min-h-0 w-full overflow-hidden border border-border/80 bg-input ${round("control")}`}
        contentClass="p-2"
        accessibilityLabel={`errand-log-scroll ${id()}`}
      >
        {lines().length === 0 ? (
          <Text class="text-xs text-muted-foreground" accessibilityLabel={`errand-log-empty ${id()}`}>
            {log().loading ? t("errands.loading") : t("errands.logEmpty")}
          </Text>
        ) : (
          <View class="gap-0" accessibilityLabel={`errand-log-text ${id()}`}>
            {lines().map((line) => (
              <Text class="font-mono text-xs text-foreground">{line === "" ? " " : line}</Text>
            ))}
          </View>
        )}
      </Scroll>
      {log().truncated ? (
        <Text class="text-xs text-warning" accessibilityLabel={`errand-log-truncated ${id()}`}>
          {t("errands.truncated")}
        </Text>
      ) : null}
      {log().error === null ? null : <ErrorBanner label={`errand-log-error ${id()}`} text={log().error ?? ""} compact />}
    </View>
  );
}

function ErrandCard(props: { errand: ErrandView }) {
  const live = (): ErrandView => errands().find((row) => row.id === props.errand.id) ?? props.errand;
  const id = (): string => props.errand.id;
  const isBusy = (): boolean => busy()[id()] === true;
  const isRunning = (): boolean => live().status === "running";
  return (
    <SectionCard
      title={live().title}
      icon="ListTodo"
      tone="primary"
      header="plain"
      label={`errand-card ${id()}`}
      action={<Badge label={`errand-status ${id()}`} text={statusText(live().status)} tone={statusTone(live().status)} />}
    >
      <View class="gap-2 p-3">
        <View tooltip={fullTip(live().command)}>
          <Text class="line-clamp-2 font-mono text-xs text-foreground" accessibilityLabel={`errand-command ${id()}`}>
            {clip(live().command, 180)}
          </Text>
        </View>
        {live().lastExit === null ? null : (
          <Text class="text-xs text-muted-foreground" accessibilityLabel={`errand-last-exit ${id()}`}>
            {`${t("errands.lastExit")}: ${live().lastExit}`}
          </Text>
        )}
        <View class="flex-row flex-wrap items-center gap-1">
          <ActionButton
            small
            icon="Play"
            label={t("errands.start")}
            accessibilityLabel={`errand-start ${id()}`}
            hint={t("errands.start")}
            disabled={isRunning() || isBusy()}
            onPress={() => void control(live(), "start")}
          />
          <ActionButton
            small
            icon="Square"
            label={t("errands.stop")}
            accessibilityLabel={`errand-stop ${id()}`}
            hint={t("errands.stop")}
            disabled={!isRunning() || isBusy()}
            onPress={() => void control(live(), "stop")}
          />
          <ActionButton
            small
            icon="RotateCcw"
            label={t("errands.restart")}
            accessibilityLabel={`errand-restart ${id()}`}
            hint={t("errands.restart")}
            disabled={isBusy()}
            onPress={() => void control(live(), "restart")}
          />
          <ActionButton
            small
            icon="Pencil"
            label={t("errands.edit")}
            accessibilityLabel={`errand-edit ${id()}`}
            hint={t("errands.edit")}
            disabled={isBusy()}
            onPress={() => openEdit(live())}
          />
          <ActionButton
            small
            icon="ScrollText"
            label={t("errands.log")}
            accessibilityLabel={`errand-log ${id()}`}
            hint={t("errands.log")}
            onPress={() => toggleLog(live())}
          />
          <ActionButton
            small
            icon="Trash2"
            label={t("errands.delete")}
            accessibilityLabel={`errand-delete ${id()}`}
            hint={t("errands.delete")}
            destructive
            disabled={isBusy()}
            onPress={() => confirmDelete.set(id())}
          />
        </View>
        {confirmDelete() === id() ? (
          <View class={`gap-2 border border-destructive p-2 ${round("control")}`} accessibilityLabel={`errand-delete-confirmation ${id()}`}>
            <Text class="text-xs text-destructive">{`${t("errands.deleteConfirm")} ${live().title}`}</Text>
            <View class="flex-row flex-wrap gap-2">
              <ActionButton
                small
                icon="Trash2"
                label={t("errands.delete")}
                accessibilityLabel={`errand-delete-confirm ${id()}`}
                destructive
                onPress={() => void control(live(), "delete")}
              />
              <ActionButton
                small
                icon="X"
                label={t("errands.cancel")}
                accessibilityLabel={`errand-delete-cancel ${id()}`}
                onPress={() => confirmDelete.set(null)}
              />
            </View>
          </View>
        ) : null}
        {logId() === id() ? <LogViewer errand={live()} /> : null}
      </View>
    </SectionCard>
  );
}

function ErrandForm() {
  const invalid = (field: keyof FormFields): boolean => formFields()[field] === true;
  const titleInvalid = () => invalid("title");
  const commandInvalid = () => invalid("command");
  const intervalInvalid = () => invalid("interval");
  return (
    <SectionCard
      title={editingId() === null ? t("errands.new") : t("errands.edit")}
      icon={editingId() === null ? "Plus" : "Pencil"}
      header="plain"
      label="errand-form"
    >
      <View class="gap-2.5 p-3">
        {formError() === null ? null : <ErrorBanner label="errand-form-error" text={formError() ?? ""} compact />}
        <View class="min-w-0 gap-1">
          <Text class={titleInvalid() ? "text-xs text-destructive" : "text-xs text-muted-foreground"}>{t("errands.field.title")}</Text>
          <Input
            accessibilityLabel="errand-title"
            value={formTitle()}
            onChange={(event) => formTitle.set(event.value)}
            disabled={saving()}
            maxLength={80}
            placeholder=""
            class={inputClass(titleInvalid())}
          />
        </View>
        <View class="min-w-0 gap-1">
          <Text class={commandInvalid() ? "text-xs text-destructive" : "text-xs text-muted-foreground"}>{t("errands.field.command")}</Text>
          <Input
            accessibilityLabel="errand-command"
            multiline
            value={formCommand()}
            onChange={(event) => formCommand.set(event.value)}
            disabled={saving()}
            maxLength={65536}
            placeholder=""
            class={inputClass(commandInvalid(), true)}
          />
        </View>
        <View class="min-w-0 gap-1">
          <Text class="text-xs text-muted-foreground">{t("errands.field.restart")}</Text>
          <Select
            accessibilityLabel="errand-restart"
            value={formRestart()}
            items={restartItems()}
            disabled={saving()}
            onChange={(event) => {
              if (event.value === null) return;
              formRestart.set(event.value === "always" ? "always" : event.value === "on-failure" ? "on-failure" : "never");
            }}
            popupClass={selectPopup()}
            itemClass={selectItem()}
            renderItem={(entry: SelectEntry) => (
              <View accessibilityLabel={`errand-restart ${entry.value}`} class="min-w-0 flex-1">
                <Text class="text-xs text-popover-foreground">{entry.title}</Text>
              </View>
            )}
            trigger={<SelectTrigger value={restartLabel(formRestart())} disabled={saving()} />}
          />
        </View>
        <View class="min-w-0 gap-1">
          <Text class={intervalInvalid() ? "text-xs text-destructive" : "text-xs text-muted-foreground"}>{t("errands.field.interval")}</Text>
          <Input
            accessibilityLabel="errand-interval"
            value={formInterval()}
            onChange={(event) => formInterval.set(event.value)}
            disabled={saving()}
            maxLength={5}
            placeholder="60"
            class={inputClass(intervalInvalid())}
          />
        </View>
        <View class="flex-row flex-wrap items-center gap-2 pt-1">
          <ActionButton
            icon="Save"
            label={t("errands.save")}
            accessibilityLabel="errand-save"
            primary
            disabled={saving()}
            onPress={() => void saveForm()}
          />
          <ActionButton icon="X" label={t("errands.cancel")} accessibilityLabel="errand-cancel" onPress={closeForm} />
        </View>
      </View>
    </SectionCard>
  );
}

export function Errands() {
  effect(() => {
    const project = currentProject();
    const id = project?.id ?? "";
    untracked(() => {
      if (loadedFor !== id) {
        loadedFor = id;
        enterProject(id);
      }
    });
  });

  effect(() => {
    const visible = panelState().active === "errands";
    untracked(() => {
      if (!visible) {
        stopLogTimer();
        return;
      }
      const id = logId();
      if (id !== null) refreshLogSoon(id);
    });
  });

  effect(() => {
    const currentId = logId();
    const text = currentId === null ? "" : (logs()[currentId]?.text ?? "");
    const length = text.length;
    if (currentId !== lastLogId) {
      lastLogId = currentId;
      lastLogLength = length;
      logAtBottom = true;
      return;
    }
    if (length > lastLogLength && logAtBottom && logScroll !== null) {
      try {
        logScroll.scrollToEnd({ animated: false });
      } catch {
        // The scroll view is not laid out yet.
      }
    }
    lastLogLength = length;
  });

  cleanup(() => {
    stopLogTimer();
    logScroll = null;
  });

  const hasProject = (): boolean => currentProject() !== null;
  const showLoading = (): boolean => loading() && errands().length === 0 && listError() === null;
  const showEmpty = (): boolean => !loading() && listError() === null && errands().length === 0;
  return (
    <View class="min-h-0 min-w-0 w-full flex-1" accessibilityLabel="panel-body-errands">
      <Scroll class="min-h-0 flex-1 overflow-hidden" contentClass="gap-2.5 p-2.5">
        <View class="gap-2">
          <Text class="text-xs leading-snug text-muted-foreground">{t("errands.description")}</Text>
          <View class="flex-row flex-wrap items-center gap-2">
            <ActionButton
              small
              icon="Plus"
              label={t("errands.new")}
              accessibilityLabel="errand-new"
              disabled={!hasProject() || formOpen()}
              onPress={openNew}
            />
          </View>
        </View>
        {hasProject() ? null : (
          <EmptyState icon="ListTodo" text={t("errands.noProject")} label="errands-no-project" />
        )}
        {hasProject() && formOpen() ? <ErrandForm /> : null}
        {actionError() === null ? null : <ErrorBanner label="errands-action-error" text={actionError() ?? ""} />}
        {hasProject() && listError() !== null ? (
          <View class="gap-2">
            <ErrorBanner label="errands-error" text={listError() ?? ""} />
            <ActionButton
              small
              icon="RefreshCw"
              label={t("errands.retry")}
              accessibilityLabel="errands-retry"
              onPress={() => {
                const id = currentProject()?.id ?? "";
                if (id !== "") void loadList(id, false);
              }}
            />
          </View>
        ) : null}
        {hasProject() && showLoading() ? (
          <Text class="px-1 text-xs text-muted-foreground" accessibilityLabel="errands-loading">
            {t("errands.loading")}
          </Text>
        ) : null}
        {hasProject() && showEmpty() ? (
          <EmptyState
            icon="ListTodo"
            text={t("errands.empty")}
            label="errands-empty"
            action={{
              label: t("errands.new"),
              icon: "Plus",
              accessibilityLabel: "errand-new-empty",
              onPress: openNew,
            }}
          />
        ) : null}
        {hasProject()
          ? errands().map((errand) => (
              <ErrandCard errand={errand} />
            ))
          : null}
      </Scroll>
    </View>
  );
}

for (const command of COMMAND_NAMES) {
  host.on<{ requestId?: number; ok?: boolean; error?: string }>(`ada.errand.${command}`, (reply) => {
    if (reply === null || typeof reply !== "object") return;
    const id = typeof reply.requestId === "number" ? reply.requestId : -1;
    const waiting = pending.get(id);
    if (waiting === undefined) return;
    pending.delete(id);
    clearTimeout(waiting.timer);
    if (reply.ok === false) {
      waiting.reject(new Error(typeof reply.error === "string" && reply.error !== "" ? reply.error : t("errands.error")));
    } else {
      waiting.resolve(reply);
    }
  });
}

host.on<ErrandChangedEvent>("ada.errand.changed", (event) => {
  if (event === null || typeof event !== "object") return;
  const projectId = typeof event.projectId === "string" ? event.projectId : "";
  const id = typeof event.id === "string" ? event.id : "";
  const status = event.status;
  if (projectId === "" || id === "" || (status !== "running" && status !== "stopped" && status !== "failed")) return;
  const project = currentProject();
  if (project === null || project.id !== projectId) return;
  if (errands().some((row) => row.id === id)) {
    errands.set(errands().map((row) => (row.id === id ? { ...row, status } : row)));
  }
  const entry = logs()[id];
  if (entry !== undefined) logs.set({ ...logs(), [id]: { ...entry, running: status === "running" } });
  if (logId() === id) refreshLogSoon(id);
  void loadList(projectId, true);
});

onPanelLeave("errands", () => {
  loadedFor = null;
  listSeq += 1;
  resetState();
});
