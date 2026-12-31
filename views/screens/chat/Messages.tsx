import { Clipboard, Scroll, Text, token, View, signal } from "nsh";
import { Button, TextView, type TextViewCodeBlock } from "nsh/base";
import { answerRefusal, eventsFor, pendingRefusal, scrollTranscriptBy, type Row, type ToolStatus } from "../../chat";
import { fmtBytes, fmtDate } from "../../format";
import { GLYPH_SIZE, Glyph, GlyphTile } from "../../glyph";
import { selectedTaskId, settingBool, t } from "../../store";
import { Badge } from "../../ui/surfaces";
import { DelegationCard, delegationsOf, isAppliedPatch, isDelegation, type Delegation } from "../panels/Delegations";
import { OpenUIMessage } from "./OpenUIMessage";
import { isOpenUI } from "./openui";
import { isDelegationTool, isJevTool, lastToolName, runIsCurrent, runIsLive, type TimelineItem } from "./timeline";
import { JevAdviceView } from "./JevAdvice";
import { ActionButton, clip, DISABLED, FOCUS, HintBox, IconButton, round, Tip } from "../../ui/kit";

/** What is unfolded, by row or run id: a long user message, a tool output, a folded run of tool calls. */
export const expanded = signal<Record<string, boolean>>({});

/** A stored choice: present even when `false`, so an explicit collapse beats a live default. */
const chosen = (id: string): boolean | undefined => {
  const state = expanded();
  return Object.prototype.hasOwnProperty.call(state, id) ? state[id] : undefined;
};
const isOpen = (id: string): boolean => chosen(id) === true;
const toggle = (id: string): void => expanded.set({ ...expanded(), [id]: !isOpen(id) });
/** The user's choice for a row, by its id or any earlier live id; undefined when never chosen. */
const rowChoice = (row: Row): boolean | undefined => {
  const direct = chosen(row.id);
  if (direct !== undefined) return direct;
  for (const id of row.aliasIds ?? []) {
    const alias = chosen(id);
    if (alias !== undefined) return alias;
  }
  return undefined;
};
/** Reasoning is collapsed unless the user opened it: streaming never auto-opens the body. */
const isReasoningOpen = (row: Row): boolean => rowChoice(row) === true;
const toggleReasoning = (row: Row): void => {
  const next = !isReasoningOpen(row);
  const state = { ...expanded(), [row.id]: next };
  for (const id of row.aliasIds ?? []) state[id] = next;
  expanded.set(state);
};

/** A user message longer than this folds, when the setting asks for it. */
const FOLD_AT = 1200;

const folds = (row: Row): boolean => row.role === "user" && settingBool("collapseLongUserMessages") && row.body.length > FOLD_AT;

function shownBody(row: Row): string {
  if (folds(row) && !isOpen(row.id)) return `${row.body.slice(0, FOLD_AT)}…`;
  return row.body;
}

/** A tool call's status as a glyph: running, done, failed, cancelled or refused. */
const TOOL_MARKS: Record<ToolStatus, { icon: "Loader2" | "Check" | "XCircle" | "CircleSlash"; tone: "primary" | "success" | "destructive" | "neutral" }> = {
  started: { icon: "Loader2", tone: "primary" },
  completed: { icon: "Check", tone: "success" },
  finished: { icon: "Check", tone: "success" },
  failed: { icon: "XCircle", tone: "destructive" },
  cancelled: { icon: "CircleSlash", tone: "neutral" },
  denied: { icon: "CircleSlash", tone: "destructive" },
};

/** Tool call row text: one NSH-clamped line inside the row, never a nowrap overflow. */
export const toolRowNameClass = "min-w-0 shrink line-clamp-1 text-xs text-foreground";
export const toolRowSummaryClass = "min-w-0 shrink line-clamp-1 text-xs text-muted-foreground";

/** The one-line content of a tool call: status glyph, name and clamped summary. */
function ToolCardRow(props: { row: () => Row }) {
  const card = () => props.row().tool;
  // Only a live call that is actually running shows as running; a missing status is completed.
  const status = (): ToolStatus => card()?.status || "completed";
  const name = (): string => ((card()?.name ?? "") === "" ? t("chat.result") : (card()?.name ?? ""));
  const summary = (): string => card()?.summary ?? "";
  return (
    <>
      <Glyph name="Wrench" size={GLYPH_SIZE.badge} tone="neutral" />
      <View accessibilityLabel={`tool-status ${status()}`} class="shrink-0">
        <Glyph name={TOOL_MARKS[status()].icon} size={GLYPH_SIZE.badge} tone={TOOL_MARKS[status()].tone} />
      </View>
      <Text class={toolRowNameClass}>{name()}</Text>
      {summary() === "" ? null : <Text class={toolRowSummaryClass}>{summary()}</Text>}
    </>
  );
}

/** One tool call: a compact one-line row; its stored output opens on demand in a toggle. */
export function ToolCardView(props: { row: () => Row }) {
  const card = () => props.row().tool;
  const stored = (): boolean => !props.row().draft;
  const open = (): boolean => isOpen(props.row().id);
  const rowClass = `min-w-0 max-w-full w-fit flex-row items-center gap-1.5 self-start border border-border bg-card px-2 py-1 ${round("control")}`;
  return (
    <View class="min-w-0 max-w-full gap-1 self-start" accessibilityLabel={`tool-card ${card()?.callId ?? props.row().id}`}>
      {stored() ? (
        <Tip
          tip={<HintBox text={open() ? t("chat.showLess") : t("chat.showMore")} align="start" />}
          class="min-w-0 max-w-full w-fit self-start"
        >
          <Button
            accessibilityLabel={`tool-output-toggle ${props.row().id}`}
            expanded={open()}
            onPress={() => toggle(props.row().id)}
            class={`${rowClass} hover:bg-accent active:bg-accent/80 ${FOCUS} ${DISABLED}`}
          >
            <ToolCardRow row={props.row} />
            <Glyph name={open() ? "ChevronDown" : "ChevronRight"} size={GLYPH_SIZE.badge} color="muted-foreground" />
          </Button>
        </Tip>
      ) : (
        <View class={rowClass}>
          <ToolCardRow row={props.row} />
        </View>
      )}
      {stored() && open() ? (
        <View
          class={`min-w-0 w-full border border-border bg-background px-2 py-1 ${round("control")}`}
          accessibilityLabel={`tool-output ${props.row().id}`}
        >
          <Text class="text-xs text-foreground">{props.row().body === "" ? t("builder.noActivity") : props.row().body}</Text>
        </View>
      ) : null}
    </View>
  );
}

/** Folded tool run toggle and its text: fit inside the column, clamped on a long tool name. */
export const toolRunToggleClass = "min-w-0 max-w-full flex-row flex-wrap items-center gap-1.5 self-start border border-border bg-card px-2 py-1 hover:bg-accent active:bg-accent/80 disabled:hover:bg-transparent";
export const toolRunCountClass = "min-w-0 max-w-full shrink line-clamp-1 text-xs text-foreground";
export const toolRunLastClass = "min-w-0 max-w-full shrink line-clamp-1 text-xs text-muted-foreground";

/** Consecutive tool calls folded into one line: how many, what the last one was, and a toggle. */
export function ToolRunView(props: { id: () => string; rows: () => Row[] }) {
  const live = () => runIsLive(props.rows());
  const current = () => runIsCurrent(props.rows());
  const open = () => current() || isOpen(props.id());
  return (
    <View class="min-w-0 max-w-full gap-1 self-start" accessibilityLabel={`tool-run ${props.id()}`}>
      <Button
        accessibilityLabel={`tool-run-toggle ${props.id()}`}
        disabled={current()}
        expanded={open()}
        onPress={() => toggle(props.id())}
        class={`${toolRunToggleClass} ${round("control")} ${FOCUS} ${DISABLED}`}
      >
        <Glyph name={open() ? "ChevronDown" : "ChevronRight"} size={GLYPH_SIZE.badge} color="muted-foreground" />
        <Glyph name="Wrench" size={GLYPH_SIZE.badge} tone="neutral" />
        <Text class={toolRunCountClass}>{`${props.rows().length} ${t("chat.toolCalls")}`}</Text>
        {lastToolName(props.rows()) === "" ? null : (
          <Text class={toolRunLastClass}>{t(live() ? "toolRunOn" : "toolRunLast").replace("{tool}", lastToolName(props.rows()))}</Text>
        )}
        {live() ? <Badge text={t("trace.running")} tone="primary" icon="Loader2" /> : null}
      </Button>
      {open() ? (
        <Each of={props.rows()} key={(row) => row.id}>
          {(row) => <ToolCardView row={row} />}
        </Each>
      ) : null}
    </View>
  );
}

/** Collapsed reasoning preview: one NSH-clamped line with an ellipsis, sized by the row. */
export const reasoningPreviewClass = "min-w-0 shrink line-clamp-1 text-xs text-muted-foreground/80";
export const reasoningTipClass = "min-w-0 max-w-full w-fit self-start";
export const reasoningToggleClass = "min-w-0 max-w-full w-fit flex-row items-center gap-1.5 self-start px-1.5 py-1 hover:bg-accent active:bg-accent/80";
export const REASONING_PREVIEW_MAX = 200;
/** Expanded live reasoning renders only a bounded tail while the stream grows; stored rows show it whole. */
export const LIVE_REASONING_RENDER_MAX = 6000;

/** First non-blank line of reasoning text, capped to a bounded one-line preview without scanning the body. */
export function reasoningPreview(raw: string): string {
  let start = 0;
  while (start < raw.length && /\s/.test(raw.charAt(start))) start += 1;
  let end = start;
  while (end < raw.length && raw.charAt(end) !== "\n" && raw.charAt(end) !== "\r") end += 1;
  const clipped = end - start > REASONING_PREVIEW_MAX;
  const line = raw.slice(start, clipped ? start + REASONING_PREVIEW_MAX : end).trimEnd();
  return clipped ? `${line}…` : line;
}

/** The reasoning text a row renders: live drafts keep only a bounded tail so markdown stays bounded. */
export function liveReasoningBody(raw: string, draft: boolean): string {
  if (!draft || raw.length <= LIVE_REASONING_RENDER_MAX) return raw;
  return `…\n${raw.slice(raw.length - LIVE_REASONING_RENDER_MAX)}`;
}

/**
 * Whether a wheel over an expanded reasoning body cannot move its inner scroll and must chain to
 * the transcript: up at the inner top, or down at its bottom (or when the inner scroll cannot move).
 */
export function reasoningChainsWheel(innerTop: number, innerContent: number, innerViewport: number, deltaY: number): boolean {
  if (!Number.isFinite(deltaY) || deltaY === 0) return false;
  const atTop = innerTop <= 0.5;
  const atBottom = innerContent <= innerViewport + 0.5 || innerTop + innerViewport >= innerContent - 0.5;
  return (deltaY < 0 && atTop) || (deltaY > 0 && atBottom);
}

/** Whether raw reasoning text has content a markdown render can draw as visible text. */
export function hasVisibleReasoningText(raw: string): boolean {
  if (raw.trim() === "") return false;
  const stripped = raw
    .replace(/^[ \t]*(```|~~~)[^\n]*$/gm, " ")
    .replace(/^[ \t]*(#{1,6}|>|[-+*]|\d+[.)])[ \t]+/gm, " ")
    .replace(/^[ \t]*([-*_])([ \t]*\1){2,}[ \t]*$/gm, " ")
    .replace(/[*_~`#>|\\[\]()!-]/g, " ")
    .replace(/\s+/g, "");
  return stripped.length > 0;
}

/** Model reasoning of a step: secondary, bounded, expandable, never merged into the answer. */
export function ReasoningView(props: { row: () => Row }) {
  const open = () => isReasoningOpen(props.row());
  const body = () => props.row().body;
  const preview = () => reasoningPreview(body());
  if (body().search(/\S/) < 0) return null;
  const rowId = props.row().id;
  let innerTop = 0;
  let innerContent = 0;
  let innerViewport = 0;
  const wheel = (event: { delta: { y: number }; deltaMode: "points" | "lines" }): void => {
    if (!open()) return;
    const deltaY = event.deltaMode === "lines" ? event.delta.y * 16 : event.delta.y;
    if (reasoningChainsWheel(innerTop, innerContent, innerViewport, deltaY)) scrollTranscriptBy(deltaY);
  };
  return (
    <View class="min-w-0 max-w-full gap-1 self-start" accessibilityLabel={`reasoning ${rowId}`}>
      <Tip
        tip={<HintBox text={open() ? t("chat.reasoningHide") : t("chat.reasoningShow")} align="start" />}
        class={reasoningTipClass}
      >
        <Button
          accessibilityLabel={`reasoning-toggle ${rowId}`}
          expanded={open()}
          onPress={() => toggleReasoning(props.row())}
          class={`${reasoningToggleClass} ${round("control")} ${FOCUS} ${DISABLED}`}
        >
          <Glyph name={open() ? "ChevronDown" : "ChevronRight"} size={GLYPH_SIZE.badge} color="muted-foreground" />
          <Glyph name="Brain" size={GLYPH_SIZE.badge} tone="neutral" />
          <Text class="shrink-0 text-xs font-medium text-muted-foreground">{t("chat.reasoning")}</Text>
          {!open() && preview() !== "" ? (
            <Text class={reasoningPreviewClass} accessibilityLabel={`reasoning-preview ${rowId}`}>{preview()}</Text>
          ) : null}
        </Button>
      </Tip>
      {open() ? (
        <View
          class={`min-w-0 w-full border border-border/60 bg-muted/30 ${round("card")}`}
          accessibilityLabel={`reasoning-body ${rowId}`}
          onWheel={wheel}
        >
          <Scroll
            accessibilityLabel={`reasoning-scroll ${rowId}`}
            bounces={false}
            class="max-h-64 min-h-0 w-full shrink-0 overflow-hidden"
            contentClass="min-w-0 gap-1 p-3"
            onScroll={(event) => {
              innerTop = event.offset.y;
              innerContent = event.contentSize.height;
              innerViewport = event.size.height;
            }}
          >
            {hasVisibleReasoningText(liveReasoningBody(body(), props.row().draft)) ? (
              <TextView
                markdown={liveReasoningBody(body(), props.row().draft)}
                options={{ streaming: props.row().draft }}
                selectable
                class="min-w-0 w-full text-xs leading-relaxed text-muted-foreground"
              />
            ) : (
              <View selectable class="min-w-0 w-full">
                <Text class="min-w-0 w-full text-xs leading-relaxed text-muted-foreground">{liveReasoningBody(body(), props.row().draft)}</Text>
              </View>
            )}
          </Scroll>
        </View>
      ) : null}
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
  // A reasoning-only assistant step has no prose bubble of its own.
  if (props.row().role === "assistant" && props.row().body.trim() === "" && props.row().tool === undefined) return null;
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
  const toolStatus = row.tool?.status ?? "";
  const refused = payload.refused === true || toolStatus === "denied" || toolStatus === "cancelled";
  const failed = toolStatus === "failed";
  const target =
    payload.target !== null && typeof payload.target === "object" && !Array.isArray(payload.target)
      ? (payload.target as Record<string, unknown>)
      : null;
  const state: Delegation["state"] =
    toolStatus === "started"
      ? "running"
      : refused
        ? "refused"
        : error !== "" || failed
          ? "error"
          : report !== "" || toolStatus === "finished" || toolStatus === "completed"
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
      ) : row().role === "thinking" ? (
        <ReasoningView row={row} />
      ) : isDelegationTool(row().tool?.name) ? (
        <InlineDelegationView row={row} />
      ) : isJevTool(row().tool?.name) ? (
        <JevAdviceView row={row} />
      ) : row().tool !== undefined ? (
        <ToolCardView row={row} />
      ) : (
        <MessageView row={row} />
      )}
    </>
  );
}
