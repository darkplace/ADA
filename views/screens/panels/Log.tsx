import { Clipboard, Scroll, cleanup, effect, signal, Text, token, View } from "nsh";
import {
  Button,
  Collapsible,
  DataTable,
  Input,
  Toggle,
  ToggleGroup,
  Toolbar,
  ToolbarGroup,
  ToolbarSeparator,
  type DataTableCell,
  type DataTableHeaderCell,
  type DataTableRef,
  type DataTableSort,
} from "nsh/base";
import { currentTask, eventsFor, openError } from "../../chat";
import { fmtClock, fmtInt, fmtUsd } from "../../format";
import { GLYPH_SIZE, Glyph } from "../../glyph";
import { onPanelLeave } from "../../panels";
import { animated, selectedTaskId, settings, t } from "../../store";
import type { TaskEventRow } from "../../types";
import { Switch } from "../../ui/inputs";
import { DISABLED, FOCUS, HintBox, Tip, clip, fill, round, scopedTrack } from "../../ui/kit";
import { Badge, EmptyState, ErrorBanner, StateBadge } from "../../ui/surfaces";
import { NoContext, PANEL_SCROLLBAR, payloadOf } from "./parts";

const SEVERITIES = ["all", "info", "warn", "error"] as const;
type SeverityFilter = (typeof SEVERITIES)[number];
type Payload = Record<string, unknown>;

const selectedEventId = signal<number | null>(null);
const severityFilter = signal<SeverityFilter>("all");
const search = signal("");
const follow = signal(true);
const copied = signal(false);
const logSort = signal<DataTableSort | null>(null);

function nextLogSort(key: string): void {
  const current = logSort();
  if (current === null || current.key !== key) logSort.set({ key, direction: "ascending" });
  else if (current.direction === "ascending") logSort.set({ key, direction: "descending" });
  else logSort.set(null);
}

onPanelLeave("task-log", () => {
  selectedEventId.set(null);
  severityFilter.set("all");
  search.set("");
  copied.set(false);
  logSort.set(null);
});

const asText = (v: unknown): string =>
  typeof v === "string" ? v : v == null ? "" : typeof v === "object" ? JSON.stringify(v) : String(v);
const first = (p: Payload, ...keys: string[]): string => keys.map((k) => asText(p[k])).find((s) => s !== "") ?? "";
const count = (v: unknown): number | null => (typeof v === "number" && Number.isFinite(v) ? v : null);
const strProp = (row: TaskEventRow, key: "agent" | "state" | "stepId"): string => {
  const direct = row[key];
  if (typeof direct === "string" && direct !== "") return direct;
  const fromPayload = row.payload?.[key];
  return typeof fromPayload === "string" ? fromPayload : "";
};

function agentOf(row: TaskEventRow): string {
  const direct = strProp(row, "agent");
  if (direct !== "") return direct;
  const fam = row.kind.split(".")[0] ?? row.kind;
  if (fam === "specialist" || fam === "sandbox" || fam === "orchestrator" || fam === "app") return fam;
  return ["chat", "tool", "model", "todos", "question"].includes(fam) ? "orchestrator" : "app";
}

const isTruncated = (row: TaskEventRow): boolean => row.truncated === true || row.payload?.truncated === true;

function severityOf(row: TaskEventRow): "info" | "warn" | "error" {
  const payload = payloadOf(row);
  const raw = typeof payload?.level === "string" ? payload.level.toLowerCase() : "";
  const state = strProp(row, "state").toLowerCase();
  const kind = row.kind.toLowerCase();
  const hasErr = typeof payload?.error === "string" && payload.error.trim() !== "";
  if (raw === "error" || raw === "err" || raw === "fatal" || state === "failed" || state === "error" || kind.includes("error") || kind === "safeguard.refusal" || hasErr) {
    return "error";
  }
  if (raw === "warn" || raw === "warning" || state === "refused" || state === "awaiting-user" || kind.includes("warn") || isTruncated(row)) {
    return "warn";
  }
  return "info";
}

const hasDetail = (row: TaskEventRow): boolean => {
  const p = payloadOf(row);
  return (p !== null && Object.keys(p).length > 0) || strProp(row, "stepId") !== "" || isTruncated(row);
};

function payloadFields(p: Payload): { label: string; value: string }[] {
  const files = Array.isArray(p.files) ? p.files.map(asText).filter((n) => n !== "").join(", ") : first(p, "files", "file", "path");
  const tokIn = count(p.inputTokens ?? p.tokensIn);
  const tokOut = count(p.outputTokens ?? p.tokensOut);
  const cost = count(p.costUsd ?? p.cost);
  return [
    { label: t("chat.input"), value: first(p, "input", "args", "request") },
    { label: t("chat.result"), value: first(p, "output", "result", "partialText", "text") },
    { label: t("settings.nativeTool"), value: first(p, "tool") },
    { label: t("trace.filter.file"), value: files },
    { label: t("tui.section.error"), value: first(p, "error") },
    { label: t("task.model"), value: first(p, "model") },
    { label: t("task.tokens"), value: tokIn === null && tokOut === null ? "" : `${fmtInt(tokIn ?? 0)} / ${fmtInt(tokOut ?? 0)}` },
    { label: t("task.cost"), value: cost === null ? "" : fmtUsd(cost) },
  ].filter((f) => f.value !== "");
}

function sanitizedPayload(p: Payload | null): Payload | null {
  if (p === null) return null;
  const out = typeof p.output === "string" ? p.output : "";
  return /^\s*(root\s*=\s*Stack|[A-Za-z]+Card\s*=\s*Card\()/m.test(out) ? { ...p, output: "[UI block]" } : p;
}

function stateLabel(state: string): string {
  const key = `state.${state === "awaiting-user" ? "awaiting" : state}`;
  const text = t(key);
  return text === key ? state : text;
}

interface LogTableRow { time: string; level: string; summary: string; }

export function Log(props?: { embedded?: boolean }) {
  const track = scopedTrack();
  const embedded = () => props?.embedded === true;
  let tableRef: DataTableRef | null = null;
  cleanup(() => {
    tableRef = null;
  });
  let lastCount = 0;
  let lastFilterSig = "";

  const events = () => eventsFor(selectedTaskId() ?? "");
  const filtered = () => {
    const needle = search().trim().toLowerCase();
    const sev = severityFilter();
    return events().filter((row) => {
      if (sev !== "all" && severityOf(row) !== sev) return false;
      if (needle === "") return true;
      const p = payloadOf(row);
      return `${agentOf(row)}\n${row.kind}\n${severityOf(row)}\n${row.summary}\n${p === null ? "" : JSON.stringify(p)}`.toLowerCase().includes(needle);
    });
  };
  const shown = () => {
    const sort = logSort();
    const list = filtered();
    if (sort === null) return list;
    const dir = sort.direction === "ascending" ? 1 : -1;
    return [...list].sort((a, b) => {
      if (sort.key === "time") return (a.at - b.at) * dir;
      if (sort.key === "level") {
        const cmp = severityOf(a).localeCompare(severityOf(b));
        return (cmp !== 0 ? cmp : a.kind.localeCompare(b.kind)) * dir;
      }
      return a.summary.localeCompare(b.summary) * dir;
    });
  };

  const activeRow = (): TaskEventRow | null => {
    const id = selectedEventId();
    return id === null ? null : (shown().find((r) => r.id === id) ?? null);
  };
  const selectedIndex = (): number | null => {
    const id = selectedEventId();
    if (id === null) return null;
    const idx = shown().findIndex((r) => r.id === id);
    return idx >= 0 ? idx : null;
  };

  effect(() => {
    const sig = `${selectedTaskId() ?? ""}\u0000${severityFilter()}\u0000${search()}`;
    const len = shown().length;
    if (currentTask() === null || events().length === 0 || len === 0) tableRef = null;
    if (sig !== lastFilterSig) { lastFilterSig = sig; lastCount = len; return; }
    if (follow() && len > lastCount && tableRef !== null) {
      try { tableRef.scrollToRow(len - 1, false); } catch { /* Table not mounted */ }
    }
    lastCount = len;
  });

  const severityLabel = (lv: SeverityFilter): string =>
    lv === "all" ? t("trace.filter.all") : lv === "warn" ? t("resource.warn") : lv === "error" ? t("tui.section.error") : "info";
  const toggleRow = (row: TaskEventRow) =>
    selectedEventId.set(!hasDetail(row) || selectedEventId() === row.id ? null : row.id);
  const detailRow = (): TaskEventRow | null => {
    const row = activeRow();
    return row && hasDetail(row) ? row : null;
  };
  const cleanDetailPayload = () => sanitizedPayload(detailRow() ? payloadOf(detailRow()!) : null);
  const copyFiltered = async () => {
    const lines = shown().map((r) => `[${fmtClock(r.at)}] ${severityOf(r).toUpperCase()} ${r.kind} (${agentOf(r)}): ${r.summary}`);
    await Clipboard.writeText(lines.join("\n"));
    copied.set(true);
  };

  return (
    <View class="min-h-0 flex-1" accessibilityLabel="panel-body-log" ref={track("dock-body:log")}>
      <View class={`gap-2.5 border-b border-border/60 ${embedded() ? "px-6 py-3" : "p-3"}`} accessibilityLabel="log-header">
        {embedded() ? null : <Text class="text-xs leading-snug text-muted-foreground">{t("ux.rebuild.logSubtitle")}</Text>}
        {currentTask() === null || events().length === 0 ? null : (
          <View class="gap-2">
            <Toolbar accessibilityLabel="log-toolbar" class="min-w-0 flex-row flex-wrap items-center justify-between gap-2">
              <View class="min-w-0 flex-row flex-wrap items-center gap-2.5">
                <Text class="font-mono text-xs font-medium tabular-nums text-muted-foreground" accessibilityLabel="log-count">
                  {severityFilter() === "all" && search().trim() === ""
                    ? fill(t("trace.events"), { n: events().length })
                    : `${fill(t("trace.events"), { n: shown().length })} / ${events().length}`}
                </Text>
                <ToggleGroup axis="horizontal" class={`inline-flex flex-row items-center border border-border/80 bg-input/60 p-0.5 ${round("control")}`}>
                  {SEVERITIES.map((lv) => {
                    const active = () => severityFilter() === lv;
                    return (
                      <Toggle
                        accessibilityLabel={`log-filter ${lv}`} pressed={active()} onChange={() => severityFilter.set(lv)}
                        class={`h-6 min-h-0 flex-row items-center justify-center px-2 text-xs font-medium ${round("chip")} ${animated() ? "transition-colors" : ""} ${FOCUS} ${DISABLED} ${active() ? "bg-primary/15 text-primary hover:bg-primary/20" : "text-muted-foreground hover:bg-accent/50 hover:text-foreground"}`}
                      >
                        <Text class={`text-xs font-medium ${active() ? "text-primary" : "text-muted-foreground"}`}>{severityLabel(lv)}</Text>
                      </Toggle>
                    );
                  })}
                </ToggleGroup>
              </View>

              <ToolbarGroup class="min-w-0 flex-row flex-wrap items-center gap-1.5">
                <View class="flex-row items-center gap-1.5">
                  <Switch accessibilityLabel={t("eventLog.follow")} checked={follow()} onChange={(checked) => follow.set(checked)} />
                  <Text class="text-xs text-muted-foreground">{t("eventLog.follow")}</Text>
                </View>
                <ToolbarSeparator class="mx-1 h-4 w-px bg-border/80" />
                <Tip tip={<HintBox text={copied() ? t("notes.copied") : t("recap.copy")} />}>
                  <Button
                    accessibilityLabel="log-copy" disabled={shown().length === 0} onPress={() => void copyFiltered()}
                    class={`h-7 flex-row items-center gap-1 border border-border/70 px-2 hover:bg-accent ${FOCUS} ${DISABLED} ${round("control")}`}
                  >
                    <Glyph name={copied() ? "Check" : "Copy"} size={12} color={copied() ? "primary" : "foreground"} />
                    <Text class="text-xs font-medium text-foreground">{copied() ? t("notes.copied") : t("recap.copy")}</Text>
                  </Button>
                </Tip>
              </ToolbarGroup>
            </Toolbar>

            <Input
              accessibilityLabel="log-search" value={search()} onChange={(e) => search.set(e.value)} placeholder={t("eventLog.search")}
              class={`h-8 w-full min-w-0 border border-border/80 bg-input px-2.5 text-xs text-foreground hover:border-ring/70 ${FOCUS} ${round("control")}`}
            />
          </View>
        )}
      </View>

      <View class="min-h-0 flex-1" accessibilityLabel="log-scroll">
        {currentTask() === null ? (
          <View class={embedded() ? "p-6" : "p-3"}><NoContext icon="ScrollText" text={t("panel.openTask")} label="log-no-task" /></View>
        ) : null}
        {currentTask() === null || openError(selectedTaskId() ?? "") === null ? null : (
          <View class={embedded() ? "px-6 pt-3" : "px-3 pt-2"}><ErrorBanner text={openError(selectedTaskId() ?? "") ?? ""} compact /></View>
        )}
        {currentTask() === null ? null : events().length === 0 ? (
          <View class={embedded() ? "p-6" : "p-3"}><EmptyState icon="ScrollText" text={t("eventLog.noMatch")} label="log-empty" /></View>
        ) : shown().length === 0 ? (
          <Text accessibilityLabel="log-no-match" class="px-3 py-8 text-center text-xs text-muted-foreground">{t("eventLog.noMatch")}</Text>
        ) : (
          <View class={`min-h-0 flex-1 gap-3 ${embedded() ? "px-6 py-4" : "p-3"}`}>
            <DataTable<LogTableRow>
              ref={(node) => { tableRef = node; }}
              accessibilityLabel="log-table"
              class="min-h-36 w-full flex-1"
              columns={[
                { key: "time", title: t("eventLog.time"), width: 64, hidden: settings().showTimestamps === false },
                { key: "level", title: t("tui.layer.event"), width: 70 },
                { key: "summary", title: t("eventLog.summary"), grow: 1, width: 196, minWidth: 196 },
              ]}
              data={shown().map((row) => ({ time: fmtClock(row.at), level: `${severityOf(row)} · ${row.kind}`, summary: row.summary }))}
              sort={logSort()} selection={{ row: selectedIndex() }}
              onRowPress={(e) => { if (shown()[e.row]) toggleRow(shown()[e.row]!); }}
              rowHeight={34} headerHeight={28} rowHeader={false} columnSelectable={false} resizableColumns={false} movableColumns={false} stripe horizontalScrollbar
              classes={{
                root: `overflow-hidden border border-border/60 bg-card/70 ${round("card")}`,
                header: "border-b border-border/60 bg-muted/30", headerCell: "px-1",
                row: "border-b border-border/50 hover:bg-accent/40", rowOdd: "bg-muted/15", rowSelected: "bg-primary/15", cell: "px-1 justify-center",
              }}
              renderHeaderCell={(cell: DataTableHeaderCell) => {
                const current = logSort();
                const active = current?.key === cell.key;
                return (
                  <Button
                    ref={track(`log:header:${cell.key}`)}
                    accessibilityLabel={cell.title}
                    onPress={() => nextLogSort(cell.key)}
                    class={`w-full min-w-0 flex-row items-center gap-1 hover:bg-accent/40 hover:text-foreground ${FOCUS} ${round("chip")}`}
                  >
                    <Text ref={track(`log:header-text:${cell.key}`)} class={`whitespace-nowrap text-xs font-medium uppercase tracking-wide ${active ? "text-foreground" : "text-muted-foreground"}`}>{cell.title}</Text>
                    {active && current?.direction === "ascending" ? <Glyph name="ChevronUp" size={GLYPH_SIZE.badge} tone="primary" /> : active && current?.direction === "descending" ? <Glyph name="ChevronDown" size={GLYPH_SIZE.badge} tone="primary" /> : null}
                  </Button>
                );
              }}
              renderCell={(cell: DataTableCell) => {
                const row = shown()[cell.row];
                if (!row) return <Text class="text-xs text-muted-foreground">{cell.text}</Text>;
                if (cell.key === "time") return <Text class="font-mono text-xs tabular-nums text-muted-foreground">{fmtClock(row.at)}</Text>;
                if (cell.key === "level") {
                  const sev = severityOf(row);
                  return (
                    <View class="min-w-0 flex-row items-center gap-1.5">
                      <Badge text={sev} tone={sev === "error" ? "bad" : sev === "warn" ? "warn" : "info"} />
                      <Text class="min-w-0 flex-1 truncate font-mono text-xs text-muted-foreground">{row.kind}</Text>
                    </View>
                  );
                }
                const state = strProp(row, "state");
                const open = selectedEventId() === row.id;
                const badge = state === "" ? null : <StateBadge state={state} text={stateLabel(state)} measure={track(`log:${row.id}:state-badge`)} />;
                return (
                  <View ref={track(`log:${row.id}:summary`)} class="w-full min-w-0">
                    {hasDetail(row) ? (
                      <Tip tip={<HintBox text={open ? t("task.showLess") : t("task.showMore")} />} class="w-full min-w-0">
                        <Button accessibilityLabel={`log-row-${row.id}`} selected={open} onPress={() => toggleRow(row)} class={`w-full min-w-0 flex-row items-center gap-1.5 text-start ${FOCUS} ${round("chip")}`}>
                          <Glyph name={open ? "ChevronDown" : "ChevronRight"} size={12} tone="neutral" />
                          <Text class="min-w-0 flex-1 truncate font-mono text-xs text-foreground">{row.summary}</Text>
                          {badge}
                        </Button>
                      </Tip>
                    ) : (
                      <View class="w-full min-w-0 flex-row items-center gap-1.5">
                        <Text class="min-w-0 flex-1 truncate font-mono text-xs text-foreground">{row.summary}</Text>
                        {badge}
                      </View>
                    )}
                  </View>
                );
              }}
            />

            <Collapsible
              open={detailRow() !== null}
              reveal
              class={`overflow-hidden border border-border/60 bg-card/70 ${round("card")}`}
              content={detailRow() === null ? undefined : (
                <Scroll class="max-h-56 overflow-hidden" contentClass="gap-2 p-3.5" scrollbar={PANEL_SCROLLBAR} accessibilityLabel={`log-payload-${detailRow()!.id}`}>
                  <View class="flex-row items-center justify-between gap-2 border-b border-border/50 pb-1.5">
                    <Text class="font-mono text-xs font-medium text-foreground">{`${detailRow()!.kind} · ${agentOf(detailRow()!)}`}</Text>
                    <Text class="font-mono text-xs tabular-nums text-muted-foreground">{fmtClock(detailRow()!.at)}</Text>
                  </View>
                  {strProp(detailRow()!, "stepId") === "" ? null : (
                    <Text class="font-mono text-xs text-muted-foreground">{fill(t("eventLog.step"), { step: strProp(detailRow()!, "stepId") })}</Text>
                  )}
                  {isTruncated(detailRow()!) ? (
                    <Text class="font-mono text-xs" style={{ color: token("warning") }}>{t("eventLog.truncated")}</Text>
                  ) : null}
                  {cleanDetailPayload() === null ? null : payloadFields(cleanDetailPayload()!).map((f) => (
                    <View class="gap-0.5" accessibilityLabel={`log-field ${f.label}`}>
                      <Text class="text-xs text-muted-foreground">{f.label}</Text>
                      <Tip tip={<HintBox text={clip(f.value, 2000)} wide />} class="min-w-0">
                        <Text class="line-clamp-3 font-mono text-xs text-foreground">{clip(f.value, 400)}</Text>
                      </Tip>
                    </View>
                  ))}
                  {cleanDetailPayload() === null ? null : (
                    <View class="gap-0.5" accessibilityLabel={`log-json-${detailRow()!.id}`}>
                      <Text class="font-mono text-xs text-foreground">{clip(JSON.stringify(cleanDetailPayload(), null, 2), 6000)}</Text>
                    </View>
                  )}
                </Scroll>
              )}
            />
          </View>
        )}
      </View>
    </View>
  );
}
