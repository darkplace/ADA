import { effect, signal, Text, untracked, View } from "nsh";
import {
  Accordion,
  AccordionHeader,
  AccordionItem,
  AccordionPanel,
  AccordionTrigger,
  Button,
  DataTable,
  DiffView,
  Tab,
  Tabs,
  TextView,
  Toggle,
  ToggleGroup,
  Toolbar,
  ToolbarGroup,
  type DataTableCell,
  type DataTableHeaderCell,
  type DataTableSort,
} from "nsh/base";
import { fmtClock } from "../../format";
import { GLYPH_SIZE, Glyph } from "../../glyph";
import { animated, t } from "../../store";
import type { PluginTraceEntry } from "../../types";
import { ActionButton, DISABLED, FOCUS, fmt, round, scopedTrack } from "../../ui/kit";
import { Badge, EmptyState, ErrorBanner, SectionCard } from "../../ui/surfaces";
import {
  clearPluginTraces,
  fetchPluginTraces,
  pluginTraceEntries,
  pluginTraceError,
  pluginTraceLoading,
} from "../../wave4";

type LevelFilter = "all" | "info" | "warn" | "error";
type TraceTab = "timeline" | "output" | "diff";

const LEVELS: readonly LevelFilter[] = ["all", "info", "warn", "error"];

function levelTone(level?: string): "success" | "warning" | "bad" | "neutral" {
  const norm = (level ?? "").toLowerCase();
  if (norm === "error" || norm === "err" || norm === "fatal") return "bad";
  if (norm === "warn" || norm === "warning") return "warning";
  if (norm === "info" || norm === "ok") return "success";
  return "neutral";
}

function matchesLevel(entry: PluginTraceEntry, filter: LevelFilter): boolean {
  if (filter === "all") return true;
  const norm = (entry.level ?? "info").toLowerCase();
  if (filter === "warn") return norm === "warn" || norm === "warning";
  if (filter === "error") return norm === "error" || norm === "err" || norm === "fatal";
  return norm !== "warn" && norm !== "warning" && norm !== "error" && norm !== "err" && norm !== "fatal";
}

function extractDiff(entry: PluginTraceEntry | null): { patch?: string; oldValue?: string; newValue?: string } | null {
  if (!entry) return null;
  const data =
    entry.data !== null && typeof entry.data === "object" && !Array.isArray(entry.data)
      ? (entry.data as Record<string, unknown>)
      : null;
  if (data) {
    if (typeof data.patch === "string" && data.patch.trim() !== "") return { patch: data.patch };
    if (typeof data.diff === "string" && data.diff.trim() !== "") return { patch: data.diff };
    if (typeof data.oldValue === "string" && typeof data.newValue === "string") {
      return { oldValue: data.oldValue, newValue: data.newValue };
    }
  }
  if (typeof entry.message === "string" && /^(diff --git |--- |\+\+\+ |@@ )/m.test(entry.message)) {
    return { patch: entry.message };
  }
  return null;
}

function entryMarkdown(entry: PluginTraceEntry | null): string {
  if (!entry) return "";
  const parts: string[] = [];
  parts.push(`### ${entry.event}`);
  if (entry.message) parts.push(entry.message);
  if (entry.data !== undefined) {
    parts.push("```json\n" + JSON.stringify(entry.data, null, 2) + "\n```");
  }
  return parts.join("\n\n");
}

interface TraceTableRow {
  time: string;
  plugin: string;
  level: string;
  event: string;
  message: string;
}

function sortEntries(list: PluginTraceEntry[], sort: DataTableSort | null): PluginTraceEntry[] {
  if (sort === null) return list;
  const dir = sort.direction === "ascending" ? 1 : -1;
  return [...list].sort((a, b) => {
    if (sort.key === "time") return (a.ts - b.ts) * dir;
    if (sort.key === "plugin") return a.pluginId.localeCompare(b.pluginId) * dir;
    if (sort.key === "level") return (a.level ?? "").localeCompare(b.level ?? "") * dir;
    if (sort.key === "event") return a.event.localeCompare(b.event) * dir;
    return (a.message ?? "").localeCompare(b.message ?? "") * dir;
  });
}

export function TracePanel(props: { pluginId?: string; inset?: boolean }) {
  const track = scopedTrack();
  const selectedPlugin = signal<string>(props.pluginId ?? "all");
  const levelFilter = signal<LevelFilter>("all");
  const activeTab = signal<TraceTab>("timeline");
  const selectedRow = signal<number | null>(null);
  const sort = signal<DataTableSort | null>(null);
  const openAccordion = signal<string[]>(["args"]);

  effect(() => {
    const pid = props.pluginId;
    untracked(() => fetchPluginTraces(pid));
  });

  const activePlugin = () => props.pluginId ?? selectedPlugin();
  const entries = () => pluginTraceEntries();
  const pluginIds = () => [...new Set(entries().map((e) => e.pluginId).filter(Boolean))];
  const filtered = () =>
    entries().filter(
      (entry) =>
        (activePlugin() === "all" || entry.pluginId === activePlugin()) && matchesLevel(entry, levelFilter()),
    );
  const rows = () => sortEntries(filtered().slice(-100), sort());
  const activeEntry = (): PluginTraceEntry | null => {
    const list = rows();
    if (list.length === 0) return null;
    const idx = selectedRow();
    return idx !== null && list[idx] ? list[idx]! : list[list.length - 1]!;
  };
  const diffSource = () => {
    const activeDiff = extractDiff(activeEntry());
    if (activeDiff) return activeDiff;
    for (let i = rows().length - 1; i >= 0; i--) {
      const found = extractDiff(rows()[i]!);
      if (found) return found;
    }
    return null;
  };
  const hasDiff = () => diffSource() !== null;
  const tableData = (): TraceTableRow[] =>
    rows().map((entry) => ({
      time: fmtClock(entry.ts),
      plugin: entry.pluginId,
      level: entry.level ?? "info",
      event: entry.event,
      message: entry.message ?? "",
    }));

  return (
    <SectionCard
      title={t("trace.title")}
      icon="Activity"
      label="trace-panel"
      inset={props.inset === true}
      action={
        <Toolbar accessibilityLabel="trace-toolbar" class="flex-row flex-wrap items-center gap-1.5">
          <Badge text={fmt(t("trace.events"), { n: filtered().length })} />
          <ToolbarGroup class="flex-row items-center gap-1">
            <ActionButton
              small
              icon="RefreshCw"
              label={t("common.refresh")}
              accessibilityLabel="trace-refresh"
              disabled={pluginTraceLoading()}
              onPress={() => fetchPluginTraces(activePlugin() === "all" ? undefined : activePlugin())}
            />
            <ActionButton
              small
              icon="Eraser"
              label={t("trace.clear")}
              accessibilityLabel="trace-clear"
              disabled={entries().length === 0}
              onPress={() => clearPluginTraces(activePlugin() === "all" ? undefined : activePlugin())}
            />
          </ToolbarGroup>
        </Toolbar>
      }
    >
      <View class="gap-2.5 border-t border-border px-4 py-3">
        <Text class="text-xs leading-snug text-muted-foreground">{t("ux.rebuild.traceSubtitle")}</Text>

        <View class="flex-row flex-wrap items-center gap-2" accessibilityLabel="trace-filters">
          <ToggleGroup
            axis="horizontal"
            class={`inline-flex flex-row items-center border border-border/80 bg-input/60 p-0.5 ${round("control")}`}
          >
            {LEVELS.map((lv) => {
              const active = () => levelFilter() === lv;
              return (
                <Toggle
                  accessibilityLabel={`trace-level-${lv}`}
                  pressed={active()}
                  onChange={() => levelFilter.set(lv)}
                  class={`h-6 min-h-0 flex-row items-center justify-center px-2 text-xs font-medium ${round("chip")} ${
                    animated() ? "transition-colors" : ""
                  } ${FOCUS} ${DISABLED} ${
                    active()
                      ? "bg-primary/15 text-primary hover:bg-primary/20"
                      : "text-muted-foreground hover:bg-accent/50 hover:text-foreground"
                  }`}
                >
                  <Text class={`text-xs font-medium ${active() ? "text-primary" : "text-muted-foreground"}`}>
                    {lv === "all" ? t("trace.filter.all") : lv}
                  </Text>
                </Toggle>
              );
            })}
          </ToggleGroup>

          {props.pluginId === undefined && pluginIds().length > 0 ? (
            <ToggleGroup
              axis="horizontal"
              class={`inline-flex flex-row flex-wrap items-center border border-border/80 bg-input/60 p-0.5 ${round("control")}`}
            >
              <Toggle
                accessibilityLabel="trace-plugin-all"
                pressed={selectedPlugin() === "all"}
                onChange={() => selectedPlugin.set("all")}
                class={`h-6 min-h-0 flex-row items-center justify-center px-2 text-xs font-medium ${round("chip")} ${FOCUS} ${DISABLED} ${
                  selectedPlugin() === "all"
                    ? "bg-primary/15 text-primary"
                    : "text-muted-foreground hover:bg-accent/50 hover:text-foreground"
                }`}
              >
                <Text
                  class={`text-xs font-medium ${selectedPlugin() === "all" ? "text-primary" : "text-muted-foreground"}`}
                >
                  {t("builder.mediaAll")}
                </Text>
              </Toggle>
              {pluginIds().map((pid) => (
                <Toggle
                  accessibilityLabel={`trace-plugin-${pid}`}
                  pressed={selectedPlugin() === pid}
                  onChange={() => selectedPlugin.set(pid)}
                  class={`h-6 min-h-0 flex-row items-center justify-center px-2 text-xs font-medium ${round("chip")} ${FOCUS} ${DISABLED} ${
                    selectedPlugin() === pid
                      ? "bg-primary/15 text-primary"
                      : "text-muted-foreground hover:bg-accent/50 hover:text-foreground"
                  }`}
                >
                  <Text
                    class={`text-xs font-medium ${selectedPlugin() === pid ? "text-primary" : "text-muted-foreground"}`}
                  >
                    {pid}
                  </Text>
                </Toggle>
              ))}
            </ToggleGroup>
          ) : null}
        </View>

        {pluginTraceError() ? <ErrorBanner text={pluginTraceError()!} compact /> : null}

        {filtered().length === 0 ? (
          <EmptyState icon="Activity" text={t("trace.empty")} label="trace-empty" />
        ) : (
          <View class="gap-2.5">
            <Tabs
              orientation="horizontal"
              accessibilityLabel="trace-tabs"
              class={`flex-row items-center gap-1 bg-muted/60 p-0.5 ${round("control")}`}
              indicatorClass={`inset-y-0.5 bg-background shadow-sm ${round("chip")}`}
            >
              {(["timeline", "output", ...(hasDiff() ? (["diff"] as const) : [])] as const).map((tabKey) => {
                const selected = () => activeTab() === tabKey;
                const label = tabKey === "timeline" ? "Timeline" : tabKey === "output" ? t("chat.result") : "Diff";
                return (
                  <Tab
                    accessibilityLabel={`trace-tab-${tabKey}`}
                    selected={selected()}
                    onPress={() => activeTab.set(tabKey)}
                    class={`flex-1 flex-row items-center justify-center px-2.5 py-1 text-xs font-medium hover:bg-accent/40 ${FOCUS} ${DISABLED} ${round("chip")}`}
                  >
                    <Text class={`text-xs font-medium ${selected() ? "text-foreground" : "text-muted-foreground"}`}>
                      {label}
                    </Text>
                  </Tab>
                );
              })}
            </Tabs>

            {activeTab() === "timeline" ? (
              <View class="gap-2">
                <DataTable<TraceTableRow>
                  accessibilityLabel="trace-entries"
                  class="w-full min-w-0"
                  style={{ height: Math.max(96, Math.min(260, rows().length * 32 + 30)) }}
                  columns={[
                    { key: "time", title: t("eventLog.time"), width: 96, sortable: true },
                    { key: "plugin", title: t("resource.plugins"), width: 140, sortable: true },
                    { key: "level", title: t("builder.status"), width: 104, sortable: true },
                    { key: "event", title: t("tui.layer.event"), width: 112, sortable: true },
                    { key: "message", title: t("eventLog.summary"), grow: 1, minWidth: 140, sortable: true },
                  ]}
                  data={tableData()}
                  sort={sort()}
                  onSortChange={(event) => sort.set(event.sort)}
                  selection={{ row: selectedRow() }}
                  onRowPress={(event) =>
                    selectedRow.set(selectedRow() === event.row ? null : event.row)
                  }
                  rowHeight={32}
                  headerHeight={28}
                  rowHeader={false}
                  columnSelectable={false}
                  resizableColumns={false}
                  movableColumns={false}
                  stripe
                  horizontalScrollbar
                  classes={{
                    root: `overflow-hidden bg-background/40 ${round("control")}`,
                    header: "border-b border-border/60 bg-muted/30",
                    headerCell: "px-2",
                    row: "border-b border-border/40 hover:bg-accent/40",
                    rowOdd: "bg-muted/15",
                    rowSelected: "bg-primary/15",
                    cell: "px-2 justify-center",
                  }}
                  renderHeaderCell={(cell: DataTableHeaderCell) => (
                    <View ref={track(`trace:header:${cell.key}`)} class="w-full flex-row items-center gap-1">
                      <Text ref={track(`trace:header-text:${cell.key}`)} class="whitespace-nowrap text-xs font-medium uppercase tracking-wide text-muted-foreground">
                        {cell.title}
                      </Text>
                      {cell.sort === "ascending" ? (
                        <Glyph name="ChevronUp" size={GLYPH_SIZE.badge} tone="primary" />
                      ) : cell.sort === "descending" ? (
                        <Glyph name="ChevronDown" size={GLYPH_SIZE.badge} tone="primary" />
                      ) : null}
                    </View>
                  )}
                  renderCell={(cell: DataTableCell) => {
                    const entry = rows()[cell.row];
                    if (!entry) return <Text class="text-xs text-muted-foreground">{cell.text}</Text>;
                    if (cell.key === "time") {
                      return (
                        <Text class="font-mono text-xs tabular-nums text-muted-foreground">
                          {fmtClock(entry.ts)}
                        </Text>
                      );
                    }
                    if (cell.key === "plugin") {
                      return (
                        <View ref={track(`trace:${cell.row}:plugin`)} class="w-full min-w-0 flex-row items-center justify-center">
                          <Badge text={entry.pluginId} measure={track(`trace:${cell.row}:plugin-badge`)} />
                        </View>
                      );
                    }
                    if (cell.key === "level") {
                      return entry.level ? (
                        <View ref={track(`trace:${cell.row}:level`)} class="w-full min-w-0 flex-row items-center justify-center">
                          <Badge text={entry.level} tone={levelTone(entry.level)} measure={track(`trace:${cell.row}:level-badge`)} />
                        </View>
                      ) : <Text class="text-xs text-muted-foreground">—</Text>;
                    }
                    if (cell.key === "event") {
                      return (
                        <Button
                          accessibilityLabel={`trace-entry-${cell.row}`}
                          onPress={() => selectedRow.set(selectedRow() === cell.row ? null : cell.row)}
                          class={`w-full min-w-0 flex-row items-center gap-1 text-start ${FOCUS} ${round("chip")}`}
                        >
                          <Glyph name="Activity" size={GLYPH_SIZE.mark} tone="neutral" />
                          <Text class="min-w-0 flex-1 truncate font-mono text-xs font-medium text-foreground">
                            {entry.event}
                          </Text>
                        </Button>
                      );
                    }
                    return <Text class="line-clamp-1 text-xs text-foreground">{cell.text || "—"}</Text>;
                  }}
                />

                {activeEntry() && activeEntry()!.data !== undefined ? (
                  <Accordion
                    multiple
                    value={openAccordion()}
                    onChange={(event) => openAccordion.set(event.value)}
                    class={`overflow-hidden bg-background/40 ${round("control")}`}
                  >
                    <AccordionItem value="args">
                      <AccordionHeader level={4}>
                        <AccordionTrigger
                          accessibilityLabel="trace-args-toggle"
                          class={`w-full flex-row items-center justify-between gap-2 px-3 py-2 text-start hover:bg-accent/40 ${FOCUS} ${DISABLED}`}
                        >
                          <View class="flex-row items-center gap-1.5">
                            <Glyph
                              name={openAccordion().includes("args") ? "ChevronDown" : "ChevronRight"}
                              size={12}
                              tone="neutral"
                            />
                            <Text class="text-xs font-medium text-foreground">
                              {`${t("chat.arguments")} · ${activeEntry()!.event}`}
                            </Text>
                          </View>
                          <Text class="font-mono text-xs tabular-nums text-muted-foreground">
                            {fmtClock(activeEntry()!.ts)}
                          </Text>
                        </AccordionTrigger>
                      </AccordionHeader>
                      <AccordionPanel reveal accessibilityLabel={t("chat.arguments")}>
                        <View class="border-t border-border/50 p-3">
                          <Text class="font-mono text-xs text-foreground">
                            {JSON.stringify(activeEntry()!.data, null, 2)}
                          </Text>
                        </View>
                      </AccordionPanel>
                    </AccordionItem>
                  </Accordion>
                ) : null}
              </View>
            ) : activeTab() === "output" ? (
              <View class={`bg-background/40 p-3 ${round("control")}`} accessibilityLabel="trace-output">
                <TextView markdown={entryMarkdown(activeEntry())} selectable class="text-sm text-foreground" />
              </View>
            ) : diffSource() ? (
              <DiffView
                accessibilityLabel="trace-diff"
                patch={diffSource()!.patch}
                oldValue={diffSource()!.oldValue}
                newValue={diffSource()!.newValue}
                layout="unified"
                inline="wordAlt"
                indicators="bars"
                lineNumbers
                background
                class={`h-64 w-full overflow-hidden border border-border/60 bg-input ${round("control")}`}
              />
            ) : null}
          </View>
        )}
      </View>
    </SectionCard>
  );
}
