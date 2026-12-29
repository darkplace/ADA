import { Clipboard, Text, token, View, signal } from "nsh";
import { Button, TextView, type TextViewCodeBlock } from "nsh/base";
import { answerRefusal, eventsFor, pendingRefusal, type Row } from "../../chat";
import { fmtBytes, fmtDate } from "../../format";
import { GLYPH_SIZE, Glyph, GlyphTile } from "../../glyph";
import { selectedTaskId, settingBool, t } from "../../store";
import { Badge } from "../../ui/surfaces";
import { DelegationCard, delegationsOf, isAppliedPatch, isDelegation, type Delegation } from "../panels/Delegations";
import { OpenUIMessage } from "./OpenUIMessage";
import { isOpenUI } from "./openui";
import { isDelegationTool, lastToolName, runIsCurrent, runIsLive, type TimelineItem } from "./timeline";
import { ActionButton, clip, DISABLED, FOCUS, IconButton, round } from "../../ui/kit";

/** What is unfolded, by row or run id: a long user message, a tool output, a folded run of tool calls. */
export const expanded = signal<Record<string, boolean>>({});

const isOpen = (id: string): boolean => expanded()[id] === true;
const toggle = (id: string): void => expanded.set({ ...expanded(), [id]: !isOpen(id) });

/** A user message longer than this folds, when the setting asks for it. */
const FOLD_AT = 1200;

const folds = (row: Row): boolean => row.role === "user" && settingBool("collapseLongUserMessages") && row.body.length > FOLD_AT;

function shownBody(row: Row): string {
  if (folds(row) && !isOpen(row.id)) return `${row.body.slice(0, FOLD_AT)}…`;
  return row.body;
}

const STATUS_KEYS = { started: "trace.running", finished: "toolFinished", denied: "toolDenied" } as const;
/** A tool call's status as a glyph: running, done, or refused. */
const TOOL_MARKS = {
  started: { icon: "Loader2", tone: "primary" },
  finished: { icon: "Check", tone: "success" },
  denied: { icon: "CircleSlash", tone: "destructive" },
} as const;

/** One tool call: name, status and summary, and the stored output behind a toggle. */
export function ToolCardView(props: { row: () => Row }) {
  const card = () => props.row().tool;
  const status = () => card()?.status || "started";
  return (
    <View
      class={`min-w-0 max-w-full gap-1 self-start border border-border bg-card px-3 py-2 ${round("card")}`}
      accessibilityLabel={`tool-card ${card()?.callId ?? props.row().id}`}
    >
      <View class="flex-row flex-wrap items-center gap-2">
        <Glyph name="Wrench" size={GLYPH_SIZE.badge} tone="neutral" />
        <Text class="text-xs text-foreground">{(card()?.name ?? "") === "" ? t("chat.result") : (card()?.name ?? "")}</Text>
        {(card()?.status ?? "") !== "" ? (
          <View class="flex-row items-center gap-1">
            <Glyph name={TOOL_MARKS[status()].icon} size={GLYPH_SIZE.badge} tone={TOOL_MARKS[status()].tone} />
            <Text
              class={card()?.status === "denied" ? "text-xs text-destructive" : "text-xs text-muted-foreground"}
              accessibilityLabel={`tool-status ${card()?.status ?? ""}`}
            >
              {t(STATUS_KEYS[status()])}
            </Text>
          </View>
        ) : null}
      </View>
      {(card()?.summary ?? "") !== "" ? <Text class="text-xs text-muted-foreground">{card()?.summary ?? ""}</Text> : null}
      {!props.row().draft ? (
        <Button
          accessibilityLabel={`tool-output-toggle ${props.row().id}`}
          onPress={() => toggle(props.row().id)}
          class={`self-start px-1 py-1 hover:bg-accent ${round("control")} ${FOCUS} ${DISABLED}`}
        >
          <Text class="text-xs text-primary">{isOpen(props.row().id) ? t("chat.showLess") : t("chat.showMore")}</Text>
        </Button>
      ) : null}
      {!props.row().draft && isOpen(props.row().id) ? (
        <View class={`border border-border bg-background px-2 py-1 ${round("control")}`} accessibilityLabel={`tool-output ${props.row().id}`}>
          <Text class="text-xs text-foreground">{props.row().body === "" ? t("builder.noActivity") : props.row().body}</Text>
        </View>
      ) : null}
    </View>
  );
}

/** Consecutive tool calls folded into one line: how many, what the last one was, and a toggle. */
export function ToolRunView(props: { id: () => string; rows: () => Row[] }) {
  const live = () => runIsLive(props.rows());
  const current = () => runIsCurrent(props.rows());
  const open = () => current() || isOpen(props.id());
  return (
    <View class="min-w-0 max-w-full gap-2 self-start" accessibilityLabel={`tool-run ${props.id()}`}>
      <Button
        accessibilityLabel={`tool-run-toggle ${props.id()}`}
        disabled={current()}
        onPress={() => toggle(props.id())}
        class={`flex-row flex-wrap items-center gap-2 self-start border border-border bg-card px-3 py-2 hover:bg-accent ${round("card")} ${FOCUS} ${DISABLED}`}
      >
        <Glyph name={open() ? "ChevronDown" : "ChevronRight"} size={GLYPH_SIZE.badge} color="muted-foreground" />
        <Glyph name="Wrench" size={GLYPH_SIZE.badge} tone="neutral" />
        <Text class="text-xs text-foreground">{`${props.rows().length} ${t("chat.toolCalls")}`}</Text>
        {lastToolName(props.rows()) === "" ? null : (
          <Text class="text-xs text-muted-foreground">{t(live() ? "toolRunOn" : "toolRunLast").replace("{tool}", lastToolName(props.rows()))}</Text>
        )}
        {live() ? <Badge text={t("trace.running")} tone="primary" icon="Loader2" /> : null}
      </Button>
      {open() ? props.rows().map((row) => <ToolCardView row={() => row} />) : null}
    </View>
  );
}

const roleName = (role: string): string => (role === "user" ? "" : role === "assistant" ? t("resource.app") : role);

function renderWrappedCodeBlock(block: TextViewCodeBlock) {
  return (
    <View
      class={`my-1 min-w-0 w-full gap-1.5 border border-border bg-muted/40 px-3 py-2 ${round("card")}`}
      accessibilityLabel="code-block-wrapped"
    >
      <View class="flex-row items-center justify-between gap-2">
        <Text class="font-mono text-xs text-muted-foreground">{block.language ?? ""}</Text>
        <IconButton
          icon="Copy"
          label="copy-code"
          hint={t("notes.copy")}
          size={GLYPH_SIZE.badge}
          onPress={() => {
            void Clipboard.writeText(block.code).catch(() => {});
          }}
        />
      </View>
      <Text class="min-w-0 w-full font-mono text-xs leading-relaxed text-foreground">
        {block.code}
      </Text>
    </View>
  );
}

/**
 * A finished reply that starts as an OpenUI program is drawn as native blocks; anything the block
 * cannot draw falls back inside it to the same text, as the legacy does. A program still streaming
 * waits for its last token, so a half-written block is never shown; a user line keeps its fold.
 */
function Body(props: { row: () => Row }) {
  const program = (): boolean => props.row().role === "assistant" && !props.row().draft && isOpenUI(props.row().body);
  return (
    <>
      {props.row().draft && props.row().body === "" ? (
        <Text class="text-sm text-foreground">{t("chat.turn.running")}</Text>
      ) : program() ? (
        <OpenUIMessage
          text={props.row().body}
          taskId={props.row().taskId ?? selectedTaskId() ?? ""}
          messageId={props.row().id}
          context={props.row().context}
        />
      ) : (
        <TextView
          markdown={props.row().role === "assistant" ? props.row().body : shownBody(props.row())}
          options={{ streaming: props.row().draft }}
          renderCodeBlock={settingBool("wrapCodeLines") ? renderWrappedCodeBlock : undefined}
          selectable
          class="text-sm text-foreground"
        />
      )}
    </>
  );
}

/** One message: who, when, the Markdown body, the fold for a long user line and its evidence count. */
export function MessageView(props: { row: () => Row }) {
  const user = () => props.row().role === "user";
  return (
    <View
      class={`min-w-0 gap-1 ${user() ? "max-w-full self-end" : "w-full max-w-3xl"}`}
      accessibilityLabel={`message ${props.row().role}`}
    >
      <View class="flex-row items-center gap-2">
        <Text class="text-xs text-muted-foreground">{roleName(props.row().role)}</Text>
        {settingBool("showTimestamps") && props.row().createdAt !== null ? (
          <Text class="text-xs text-muted-foreground" accessibilityLabel={`message-time ${props.row().id}`}>
            {fmtDate(props.row().createdAt ?? 0)}
          </Text>
        ) : null}
      </View>
      <View class={user() ? `bg-accent px-3 py-2 ${round("card")}` : `border border-border bg-card px-3 py-2 ${round("card")}`}>
        <Body row={props.row} />
        {user() ? (props.row().attachments ?? []).map((file) => (
          <Text class="font-mono text-xs text-muted-foreground" accessibilityLabel={`message-attachment ${file.path}`}>
            {file.size === undefined ? file.name : `${file.name} · ${fmtBytes(file.size)}`}
          </Text>
        )) : null}
      </View>
      {folds(props.row()) ? (
        <Button
          accessibilityLabel={isOpen(props.row().id) ? `show-less ${props.row().id}` : `show-more ${props.row().id}`}
          onPress={() => toggle(props.row().id)}
          class={`self-end px-1 py-1 hover:bg-accent ${round("control")} ${FOCUS} ${DISABLED}`}
        >
          <Text class="text-xs text-primary">{isOpen(props.row().id) ? t("chat.showLess") : t("chat.showMore")}</Text>
        </Button>
      ) : null}
      {props.row().evidenceCount > 0 ? (
        <View class="flex-row items-center gap-1" accessibilityLabel={`message-evidence ${props.row().id}`}>
          <Glyph name="Paperclip" size={GLYPH_SIZE.badge} tone="neutral" />
          <Text class="text-xs text-muted-foreground">{t("project.evidenceCount").replace("{n}", String(props.row().evidenceCount))}</Text>
        </View>
      ) : null}
    </View>
  );
}

function parseToolPayload(body: string): Record<string, unknown> {
  const trimmed = body.trim();
  if (!trimmed.startsWith("{")) return {};
  try {
    const parsed = JSON.parse(trimmed) as unknown;
    return parsed !== null && typeof parsed === "object" && !Array.isArray(parsed) ? (parsed as Record<string, unknown>) : {};
  } catch {
    return {};
  }
}

function stableNumericId(seed: string): number {
  let hash = 0;
  for (let i = 0; i < seed.length; i += 1) {
    hash = ((hash << 5) - hash + seed.charCodeAt(i)) | 0;
  }
  return Math.abs(hash) + 1;
}

function fallbackDelegation(row: Row): Delegation {
  const payload = parseToolPayload(row.body);
  const str = (key: string): string => (typeof payload[key] === "string" ? (payload[key] as string) : "");
  const num = (key: string): number => (typeof payload[key] === "number" && Number.isFinite(payload[key] as number) ? (payload[key] as number) : 0);
  const strList = (key: string): string[] =>
    Array.isArray(payload[key]) ? (payload[key] as unknown[]).filter((v): v is string => typeof v === "string" && v !== "") : [];
  const report = str("report") || (row.body.trim().startsWith("{") ? "" : row.body);
  const error = str("error");
  const refused = payload.refused === true || row.tool?.status === "denied";
  const target =
    payload.target !== null && typeof payload.target === "object" && !Array.isArray(payload.target)
      ? (payload.target as Record<string, unknown>)
      : null;
  const state: Delegation["state"] =
    row.tool?.status === "started"
      ? "running"
      : refused
        ? "refused"
        : error !== ""
          ? "error"
          : report !== "" || row.tool?.status === "finished"
            ? "report"
            : null;
  const summary = row.tool?.summary ?? "";
  const objective = str("objective");
  const title = clip((objective || summary || report || error).split(/\r?\n/)[0]?.trim() || t("delegation.specialist"), 120);
  const at = row.createdAt ?? 0;
  return {
    id: stableNumericId(row.tool?.callId || row.id),
    callId: row.tool?.callId ?? "",
    at,
    lastAt: at,
    request: null,
    target,
    context: null,
    brief: "",
    objective,
    title,
    events: [],
    report,
    reportChecked: payload.checked === true ? true : payload.checked === false ? false : null,
    reportReason: str("reason"),
    validationErrors: strList("validationErrors"),
    repairs: [],
    contractFailures: [],
    evidence: [],
    reportFiles: [],
    copiedIn: strList("copiedIn"),
    produced: strList("produced"),
    patchId: str("patchId"),
    applied: strList("applied"),
    tokensIn: num("tokensIn"),
    tokensOut: num("tokensOut"),
    costUsd: num("costUsd"),
    refused,
    error,
    state,
  };
}

/** Inline specialist delegation card rendered in the chat transcript (`DelegationCard`). */
export function InlineDelegationView(props: { row: () => Row }) {
  const delegation = (): Delegation => {
    const row = props.row();
    const taskId = row.taskId ?? selectedTaskId() ?? "";
    const callId = row.tool?.callId ?? "";
    if (taskId !== "" && callId !== "") {
      const recorded = delegationsOf(
        eventsFor(taskId).filter((event) => isDelegation(event.kind) || isAppliedPatch(event.kind) || event.kind === "safeguard.refusal"),
      );
      const match = recorded.find((entry) => entry.callId === callId);
      if (match !== undefined) return match;
    }
    return fallbackDelegation(row);
  };
  return (
    <View class="w-full max-w-3xl" accessibilityLabel={`inline-delegation ${props.row().tool?.callId ?? props.row().id}`}>
      <DelegationCard delegation={delegation()} keyPrefix={`inline:${props.row().id}:`} />
    </View>
  );
}

/** Interactive safeguard refusal card (`ada.chat.refusal` / `ada.chat.refusal.answer`). */
export function RefusalCard() {
  const refusal = () => pendingRefusal();
  return (
    <>
      {refusal() === null ? null : refusal()!.decision !== null ? (
        <View
          class={`flex-row flex-wrap items-center gap-2 border border-border bg-card px-3 py-2 ${round("card")}`}
          accessibilityLabel="refusal-card"
        >
          <Glyph name="ShieldAlert" size={GLYPH_SIZE.badge} tone="warning" />
          <Badge tone="warn" text={t("state.refused")} />
          {refusal()!.chosen ? (
            <Badge tone="info" text={`${refusal()!.chosen!.runtime} · ${refusal()!.chosen!.model}`} />
          ) : (
            <Badge tone="neutral" text={t("common.cancel")} />
          )}
        </View>
      ) : (
        <View
          class={`gap-2 border bg-card px-3 py-3 ${round("card")}`}
          style={{ borderColor: token("warning") }}
          accessibilityLabel="refusal-card"
        >
          <View class="flex-row flex-wrap items-center gap-2">
            <GlyphTile name="ShieldAlert" tone="warning" small />
            <Badge tone="warn" text={t("state.refused")} />
            {refusal()!.runtime !== "" ? <Badge text={refusal()!.runtime} /> : null}
            {refusal()!.model !== "" ? <Badge text={refusal()!.model} /> : null}
          </View>
          <Text class="text-sm text-foreground" accessibilityLabel="refusal-reason">
            {refusal()!.reason !== "" ? refusal()!.reason : t("chat.permissionReason.delegate")}
          </Text>
          <View class="flex-row flex-wrap justify-end gap-2">
            {refusal()!.alternatives.map((alt) => (
              <ActionButton
                icon="RotateCcw"
                label={`${t("app.viewErrorRetry")} · ${alt.runtime} (${alt.model})`}
                accessibilityLabel={`refusal-retry ${alt.runtime} ${alt.model}`}
                primary
                onPress={() => answerRefusal("retry", alt)}
              />
            ))}
            <ActionButton
              icon="X"
              label={t("common.cancel")}
              accessibilityLabel="refusal-cancel"
              destructive
              onPress={() => answerRefusal("cancel")}
            />
          </View>
        </View>
      )}
    </>
  );
}

/** One entry of the timeline: a delegation card, a tool card, a message or a folded run of tool calls. */
export function TimelineEntry(props: { item: () => TimelineItem }) {
  const row = (): Row => {
    const item = props.item();
    return item.kind === "row" ? item.row : (item.rows[0] as Row);
  };
  const rows = (): Row[] => {
    const item = props.item();
    return item.kind === "tools" ? item.rows : [];
  };
  return (
    <>
      {props.item().kind === "tools" ? (
        <ToolRunView id={() => props.item().id} rows={rows} />
      ) : isDelegationTool(row().tool?.name) ? (
        <InlineDelegationView row={row} />
      ) : row().tool !== undefined ? (
        <ToolCardView row={row} />
      ) : (
        <MessageView row={row} />
      )}
    </>
  );
}
