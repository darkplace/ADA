import { Scroll, Text, View, host, signal, token, type JSX, type ViewRef } from "nsh";
import {
  Button,
  DataTable,
  Toggle,
  ToggleGroup,
  Toolbar,
  ToolbarGroup,
  type DataTableCell,
  type DataTableColumn,
  type DataTableHeaderCell,
  type DataTableSort,
} from "nsh/base";
import { Bar, Grid, Plot, PlotAxis, Rule } from "nsh/base/plot";
import { fmtTokens, fmtUsd } from "../../format";
import { GLYPH_SIZE, Glyph } from "../../glyph";
import { onPanelLeave } from "../../panels";
import { animated, snapshot, t } from "../../store";
import {
  type UsageLedger,
  type UsageLedgerBucket,
  type UsageLedgerTask,
  type UsageLedgerWindow,
  refreshQuotas,
  refreshUsage,
  usageProbe,
} from "../../system-probes";
import { DISABLED, FOCUS, IconButton, Section, fill, round, scopedTrack } from "../../ui/kit";
import { Badge, ErrorBanner, TonePanel } from "../../ui/surfaces";
import { Ring } from "../../ui/data";
import { ShareDonut } from "../../ui/usage-charts";
import { tokenShareRows } from "../../ui/usage-model";
import {
  AccountCards,
  BucketShareDonut,
  BudgetDonut,
  QuotaWindowCards,
  UsageTabs,
  type UsageTabId,
} from "../../ui/usage-sections";
import { exportUsageCsv, normalizeRuntimeHealthList, runtimeHealthMap, usageExportBusy, usageExportResult } from "../../wave4";
import { PANEL_SCROLLBAR } from "./parts";

type WindowKey = "5h" | "week" | "month";

const selected = signal<WindowKey>("5h");
const tab = signal<UsageTabId>("accounts");
const providerSort = signal<DataTableSort | null>({ key: "cost", direction: "descending" });
const projectSort = signal<DataTableSort | null>({ key: "cost", direction: "descending" });
const topTasksSort = signal<DataTableSort | null>({ key: "cost", direction: "descending" });

onPanelLeave("usage", () => selected.set("5h"));

const WINDOW_LABEL: Record<WindowKey, string> = { "5h": "pbWindow5h", week: "pbWindowWeek", month: "pbWindowMonth" };

const TABLE_CLASSES = () => ({
  root: `w-full min-w-0 overflow-hidden border border-border/60 bg-card/70 ${round("card")}`,
  header: "border-b border-border/60 bg-muted/30",
  headerCell: "px-1.5",
  row: "border-b border-border/50 hover:bg-accent/40",
  rowOdd: "bg-muted/15",
  cell: "px-1.5 justify-center",
});

function nextSort(current: DataTableSort | null, key: string): DataTableSort | null {
  if (current === null || current.key !== key) return { key, direction: "ascending" };
  if (current.direction === "ascending") return { key, direction: "descending" };
  return null;
}

function renderSortHeader(
  cell: DataTableHeaderCell,
  rightKeys: readonly string[],
  track: (key: string) => (view: ViewRef) => void,
  prefix: string,
  sort: DataTableSort | null,
  onSort: (key: string) => void,
) {
  const right = rightKeys.includes(cell.key);
  const active = sort?.key === cell.key;
  return (
    <Button
      ref={track(`${prefix}:header:${cell.key}`)}
      accessibilityLabel={cell.title}
      onPress={() => onSort(cell.key)}
      class={`w-full min-w-0 flex-row items-center gap-1 hover:bg-accent/40 hover:text-foreground ${FOCUS} ${round("chip")} ${right ? "justify-end" : "justify-start"}`}
    >
      <Text ref={track(`${prefix}:header-text:${cell.key}`)} class={`whitespace-nowrap text-xs font-medium uppercase tracking-wide ${active ? "text-foreground" : "text-muted-foreground"}`}>{cell.title}</Text>
      {active && sort?.direction === "ascending" ? <Glyph name="ChevronUp" size={GLYPH_SIZE.badge} tone="primary" /> : active && sort?.direction === "descending" ? <Glyph name="ChevronDown" size={GLYPH_SIZE.badge} tone="primary" /> : null}
    </Button>
  );
}

function refresh(): void {
  refreshUsage();
  refreshQuotas();
  try { host.post("ada.refresh", null); } catch { /* No host: keep current snapshot. */ }
}

function LedgerWindows(props: { windows: UsageLedgerWindow[] }) {
  const hovered = signal<UsageLedgerWindow | null>(null);
  const active = () => props.windows.find((w) => w.key === selected()) ?? props.windows[0];
  const maxCost = () => Math.max(0.01, ...props.windows.map((w) => w.costUsd));
  const midCost = () => maxCost() / 2;
  const activeTotal = () => (active() ? active()!.tokensIn + active()!.tokensOut : 0);

  return (
    <View class="gap-2.5" accessibilityLabel="usage-windows">
      <View class="flex-row flex-wrap items-center justify-between gap-2">
        <Section icon="BarChart3" text={t("usage.windows")} hint={t("usage.windowsHint")} />
        <ToggleGroup axis="horizontal" class={`inline-flex flex-row items-center border border-border/80 bg-input/60 p-0.5 ${round("control")}`}>
          {props.windows.map((win) => {
            const isOn = () => selected() === win.key;
            return (
              <Toggle
                accessibilityLabel={`usage-window ${win.key}`}
                pressed={isOn()}
                onChange={() => selected.set(win.key)}
                class={`h-7 min-h-0 shrink-0 flex-row items-center justify-center px-2.5 text-xs font-medium ${round("chip")} ${animated() ? "transition-colors" : ""} ${FOCUS} ${DISABLED} ${isOn() ? "bg-primary/15 text-primary hover:bg-primary/20" : "text-muted-foreground hover:bg-accent/50 hover:text-foreground"}`}
              >
                <Text class={`whitespace-nowrap text-xs font-medium ${isOn() ? "text-primary" : "text-muted-foreground"}`}>{t(WINDOW_LABEL[win.key])}</Text>
              </Toggle>
            );
          })}
        </ToggleGroup>
      </View>

      {props.windows.length > 0 ? (
        <View class={`gap-3 border border-border/60 bg-card/70 p-4 ${round("card")}`} accessibilityLabel="usage-windows-chart">
          <Plot
            data={props.windows}
            xScale={{ type: "band", paddingInner: 0.32, paddingOuter: 0.16 }}
            yScale={{ type: "linear", domain: [0, maxCost()] }}
            accessibilityLabel={t("usage.windows")}
            accessibilityValue={{ text: hovered() ? `${t(WINDOW_LABEL[hovered()!.key])}: ${fmtUsd(hovered()!.costUsd)}` : fmtUsd(active()?.costUsd ?? 0) }}
            onHoverChange={({ index }) => hovered.set(index === null ? null : (props.windows[index] ?? null))}
            tooltipContent={hovered() ? (
              <View class={`border border-border bg-popover px-2 py-1 shadow-md ${round("control")}`}>
                <Text class="font-mono text-xs font-medium tabular-nums text-popover-foreground">{`${t(WINDOW_LABEL[hovered()!.key])} · ${fmtUsd(hovered()!.costUsd)}`}</Text>
              </View>
            ) : undefined}
            crossLineClass="w-full bg-accent/20"
            class="mb-5 ml-12 h-28"
          >
            <Grid y={[0, midCost(), maxCost()]} style={{ stroke: token("border") }} />
            <Bar value="costUsd" cornerRadii={{ topLeft: 4, topRight: 4 }} inactiveOpacity={0.55} style={{ fill: token("primary") }} />
            <Rule value="costUsd" base={0} style={{ stroke: token("chart-2"), strokeWidth: 1.5 }} />
            <PlotAxis placement="left" tickValues={[0, midCost(), maxCost()]} format={(v) => fmtUsd(v)} labelClass="pr-2 font-mono text-xs tabular-nums text-muted-foreground" />
            <PlotAxis placement="bottom" format={(i) => (props.windows[i] ? t(WINDOW_LABEL[props.windows[i]!.key]) : "")} labelClass="pt-1.5 text-xs text-muted-foreground" />
          </Plot>

          {active() ? (
            <View class="gap-2 border-t border-border/50 pt-2.5" accessibilityLabel="usage-window-detail">
              <View class="flex-row items-baseline justify-between gap-2">
                <Text class="text-xs font-medium text-foreground">{t(WINDOW_LABEL[active()!.key])}</Text>
                <Text class="font-mono text-base font-semibold tabular-nums text-foreground">{fmtUsd(active()!.costUsd)}</Text>
              </View>
              <View class="flex-row items-center justify-between gap-2">
                <Text class="font-mono text-xs tabular-nums text-muted-foreground">
                  {`${fmtTokens(active()!.tokensIn)} ${t("usage.tokensIn")} · ${fmtTokens(active()!.tokensOut)} ${t("usage.tokensOut")}`}
                </Text>
                <Text class="font-mono text-xs tabular-nums text-muted-foreground">{`${active()!.tasks} ${t("usage.tasks")}`}</Text>
              </View>
              <View class="gap-1.5" accessibilityLabel={`usage-tokens ${active()!.key}`}>
                <Text class="text-xs font-semibold uppercase tracking-wide text-muted-foreground">{t("usage.tokensShare")}</Text>
                <ShareDonut
                  rows={tokenShareRows(active()!)}
                  format={fmtTokens}
                  centerText={fmtTokens(activeTotal())}
                  centerCaption={t("usage.tokensShare")}
                  accessibilityLabel={`usage-tokens-share ${active()!.key}`}
                  size={92}
                />
              </View>
            </View>
          ) : null}
        </View>
      ) : null}
    </View>
  );
}

function UsageTable<T extends object>(props: {
  label: string; columns: DataTableColumn[]; data: T[]; sort: DataTableSort | null;
  onSortChange: (sort: DataTableSort | null) => void; rightKeys: readonly string[];
  rowHeight?: number; renderCell: (cell: DataTableCell) => JSX.Element;
}) {
  const track = scopedTrack();
  const rowH = props.rowHeight ?? 34;
  return (
    <DataTable<T>
      accessibilityLabel={props.label}
      class="w-full min-w-0"
      style={{ height: Math.max(68, Math.min(260, props.data.length * rowH + 30)) }}
      columns={props.columns} data={props.data} sort={props.sort}
      rowHeight={rowH} headerHeight={28} rowHeader={false} rowSelectable={false} columnSelectable={false} resizableColumns={false} movableColumns={false} stripe horizontalScrollbar
      classes={TABLE_CLASSES()}
      renderHeaderCell={(cell) => renderSortHeader(cell, props.rightKeys, track, props.label, props.sort, (key) => props.onSortChange(nextSort(props.sort, key)))}
      renderCell={props.renderCell}
    />
  );
}

function SpendBuckets(props: { kind: "provider" | "project"; buckets: UsageLedgerBucket[] }) {
  const sort = () => (props.kind === "provider" ? providerSort() : projectSort());
  const setSort = (next: DataTableSort | null) => (props.kind === "provider" ? providerSort.set(next) : projectSort.set(next));
  const rows = () => {
    const s = sort();
    const key = s?.key ?? "cost";
    const dir = s?.direction === "ascending" ? 1 : -1;
    return [...props.buckets].sort((a, b) => (key === "label" ? a.label.localeCompare(b.label) : key === "tasks" ? a.tasks - b.tasks : a.costUsd - b.costUsd) * dir);
  };
  const maxCost = () => Math.max(0.01, ...props.buckets.map((i) => i.costUsd));
  const data = () => rows().map((b) => {
    const denom = b.capUsd && b.capUsd > 0 ? b.capUsd : maxCost();
    const share = denom > 0 && b.costUsd > 0 ? Math.min(100, Math.round((b.costUsd / denom) * 100)) : 0;
    return {
      label: b.label,
      tasks: `${b.tasks} ${t("usage.tasks")}`,
      share: `${share}%`,
      cost: fmtUsd(b.costUsd),
    };
  });

  return (
    <View class="gap-1.5" accessibilityLabel={`usage-by-${props.kind}`}>
      <Section icon={props.kind === "provider" ? "Coins" : "Folder"} text={props.kind === "provider" ? t("usage.byProvider") : t("usage.byProject")} hint={props.kind === "provider" ? t("usage.byProviderHint") : t("usage.byProjectHint")} />
      {rows().length === 0 ? (
        <View class={`border border-border/60 bg-card/70 px-3 py-2.5 ${round("card")}`}>
          <Text class="text-xs text-muted-foreground">{t("usage.noData")}</Text>
        </View>
      ) : (
        <UsageTable
          label={`usage-by-${props.kind}-table`}
          columns={[
            { key: "label", title: props.kind === "provider" ? t("usage.provider") : t("np.name"), grow: 1, width: 100, minWidth: 100 },
            { key: "tasks", title: t("usage.tasks"), width: 76, align: "end" },
            { key: "share", title: "%", width: 56 },
            { key: "cost", title: t("usage.cost"), width: 84, align: "end" },
          ]}
          data={data()} sort={sort()} onSortChange={setSort} rightKeys={["tasks", "cost"]}
          renderCell={(cell) => {
            const b = rows()[cell.row];
            if (!b) return <Text class="text-xs text-muted-foreground">{cell.text}</Text>;
            if (cell.key === "share") {
              const denom = b.capUsd && b.capUsd > 0 ? b.capUsd : maxCost();
              const share = denom > 0 && b.costUsd > 0 ? Math.min(100, Math.max(2, Math.round((b.costUsd / denom) * 100))) : 0;
              return (
                <View class="items-center">
                  <Ring ratio={share / 100} size={30} tone={share >= 100 ? "destructive" : "primary"} text={`${share}%`} textClass="text-xs font-medium tabular-nums text-foreground" label={`meter ${b.label}`} />
                </View>
              );
            }
            return (
              <Text class={`w-full ${cell.key === "cost" ? "text-end font-mono text-xs tabular-nums text-foreground" : cell.key === "tasks" ? "text-end font-mono text-xs tabular-nums text-muted-foreground" : "line-clamp-1 text-xs text-foreground"}`}>
                {cell.text}
              </Text>
            );
          }}
        />
      )}
    </View>
  );
}

function TopTasks(props: { tasks: UsageLedgerTask[] }) {
  if (props.tasks.length === 0) return null;
  const sorted = () => {
    const s = topTasksSort();
    const key = s?.key ?? "cost";
    const dir = s?.direction === "ascending" ? 1 : -1;
    return [...props.tasks.slice(0, 5)].sort((a, b) =>
      (key === "task" ? (a.request || a.id).localeCompare(b.request || b.id) : key === "provider" ? (a.provider || "").localeCompare(b.provider || "") : a.costUsd - b.costUsd) * dir,
    );
  };
  return (
    <View class="gap-1.5" accessibilityLabel="usage-top-tasks">
      <Section icon="ListChecks" text={t("usage.topTasks")} />
      <UsageTable
        label="usage-top-tasks-table" rowHeight={32}
        columns={[
          { key: "task", title: t("usage.task"), grow: 1, width: 84, minWidth: 84 },
          { key: "provider", title: t("usage.provider"), width: 100 },
          { key: "cost", title: t("usage.cost"), width: 84, align: "end" },
        ]}
        data={sorted().map((task) => ({ task: task.request || task.id, provider: `${task.project || "—"} · ${task.provider || "—"}`, cost: fmtUsd(task.costUsd) }))}
        sort={topTasksSort()} onSortChange={topTasksSort.set} rightKeys={["cost"]}
        renderCell={(cell) => (
          <Text class={`line-clamp-1 w-full ${cell.key === "cost" ? "text-end font-mono text-xs tabular-nums text-foreground" : cell.key === "provider" ? "text-xs text-muted-foreground" : "text-xs text-foreground"}`}>
            {cell.text}
          </Text>
        )}
      />
    </View>
  );
}

function SpendShare(props: { kind: "provider" | "project"; buckets: UsageLedgerBucket[] }) {
  return (
    <View class="gap-2" accessibilityLabel={`usage-by-${props.kind}`}>
      <Section
        icon={props.kind === "provider" ? "Coins" : "Folder"}
        text={props.kind === "provider" ? t("usage.byProvider") : t("usage.byProject")}
        hint={props.kind === "provider" ? t("usage.byProviderHint") : t("usage.byProjectHint")}
      />
      <View class={`border border-border/60 bg-card/70 p-3.5 ${round("card")}`}>
        <BucketShareDonut kind={props.kind} buckets={props.buckets} />
      </View>
    </View>
  );
}

function Plans() {
  const runtimes = () => {
    const fromSnap = normalizeRuntimeHealthList(snapshot().runtimeHealth);
    return fromSnap.length > 0 ? fromSnap : Object.values(runtimeHealthMap());
  };
  return (
    <View class="gap-2" accessibilityLabel="usage-plans">
      {runtimes().length === 0 ? null : (
        <>
          <Section icon="Bot" text={t("usage.plans")} hint={t("usage.plansHint")} />
          <View class={`overflow-hidden border border-border/60 bg-card/70 ${round("card")}`}>
            {runtimes().map((rt, idx) => {
              const installed =
                typeof rt.installed === "boolean"
                  ? rt.installed
                  : typeof rt.cliInstalled === "boolean"
                    ? rt.cliInstalled
                    : undefined;
              const ready = installed !== undefined ? installed : Boolean(rt.ready);
              return (
                <View class={`min-w-0 flex-row flex-wrap items-center justify-between gap-2 px-3.5 py-2.5 ${idx === 0 ? "" : "border-t border-border/50"}`}>
                  <View class="min-w-0 flex-1 gap-0.5">
                    <Text class="min-w-0 text-xs font-medium text-foreground">{rt.label ?? rt.runtime}</Text>
                    <Text class="line-clamp-1 min-w-0 text-xs text-muted-foreground">{rt.account ?? t("usage.notExposed")}</Text>
                  </View>
                  <Badge text={rt.plan ? fill(t("usage.plan"), { plan: rt.plan }) : ready ? t("runtime.ready") : t("runtime.notReady")} tone={ready ? "success" : "warning"} />
                </View>
              );
            })}
          </View>
        </>
      )}
    </View>
  );
}

export function Usage(props?: { embedded?: boolean }) {
  const embedded = () => props?.embedded === true;
  const exp = () => usageExportResult();
  const ledger = (): UsageLedger | undefined => usageProbe()?.ledger;
  const allTime = (): number => snapshot().tasks.reduce((sum, task) => sum + task.costUsd, 0);
  const tabs = () => [
    { id: "accounts" as UsageTabId, label: t("usage.tabAccounts") },
    { id: "spend" as UsageTabId, label: t("usage.tabSpend") },
    { id: "quotas" as UsageTabId, label: t("usage.tabQuotas") },
    { id: "tasks" as UsageTabId, label: t("usage.tabTasks") },
  ];

  return (
    <View class="min-h-0 flex-1" accessibilityLabel="panel-body-usage">
      <View class={`gap-1.5 border-b border-border/60 ${embedded() ? "px-6 py-3" : "px-3 py-2.5"}`} accessibilityLabel="usage-header">
        <View class="flex-row flex-wrap items-center justify-between gap-2">
          <Badge text={t("usage.allProjects")} />
          <Toolbar accessibilityLabel="usage-header-actions" class="flex-row items-center gap-0.5">
            <ToolbarGroup class="flex-row items-center gap-0.5">
              <IconButton icon="Download" label="usage-export-csv" hint={t("spend.export")} disabled={usageExportBusy()} onPress={() => exportUsageCsv()} />
              <IconButton icon="RefreshCw" label="usage-refresh" hint={t("common.refresh", "refreshAction")} onPress={refresh} />
            </ToolbarGroup>
          </Toolbar>
        </View>
        {embedded() ? null : <Text class="text-xs leading-snug text-muted-foreground">{t("ux.rebuild.usageSubtitle")}</Text>}
      </View>

      <View class={embedded() ? "px-6 pt-2" : "px-3 pt-2"}>
        <UsageTabs value={tab()} onChange={(id) => tab.set(id)} tabs={tabs()} accessibilityLabel="usage-tabs" />
      </View>

      <Scroll class="min-h-0 flex-1 overflow-hidden" contentClass={embedded() ? "gap-6 px-6 py-5" : "gap-3.5 px-3 pt-3 pb-5"} scrollbar={PANEL_SCROLLBAR} accessibilityLabel="usage-scroll">
        {exp()?.error ? <ErrorBanner text={exp()!.error!} compact /> : null}
        {exp()?.ok ? (
          <TonePanel tone="info" label="usage-export-ok">
            <Text class="text-xs text-foreground">{exp()!.path ? `${t("tvExported")}: ${exp()!.path!}` : t("settings.saved")}</Text>
          </TonePanel>
        ) : null}
        {tab() === "accounts" ? (
          <View class="gap-3.5">
            <View class="gap-2">
              <Section icon="Wallet" text={t("usage.accounts")} hint={t("usage.accountsHint")} />
              <AccountCards />
            </View>
            <View class="gap-2">
              <Section icon="Gauge" text={t("usage.quotas")} hint={t("usage.quotaHint")} />
              <QuotaWindowCards />
            </View>
            <Plans />
          </View>
        ) : tab() === "spend" ? (
          <View class={embedded() ? "gap-5" : "gap-3.5"}>
            {ledger() ? (
              <BudgetDonut
                total={ledger()!.totalUsd}
                cap={ledger()!.monthlyCapUsd}
                warnPercent={ledger()!.warnPercent}
                tasks={ledger()!.tasks}
                allTime={allTime()}
              />
            ) : (
              <Text class="text-xs text-muted-foreground">{t("usage.noData")}</Text>
            )}
            {ledger() ? <LedgerWindows windows={ledger()!.windows} /> : null}
            {ledger() ? (
              <View class={embedded() ? "grid grid-cols-2 gap-5" : "gap-3.5"}>
                <SpendShare kind="provider" buckets={ledger()!.byProvider} />
                <SpendShare kind="project" buckets={ledger()!.byProject} />
              </View>
            ) : null}
          </View>
        ) : tab() === "quotas" ? (
          <View class="gap-2">
            <Section icon="Gauge" text={t("usage.quotas")} hint={t("usage.quotaHint")} />
            <QuotaWindowCards source />
          </View>
        ) : (
          <View class="gap-3.5">
            {ledger() ? (
              <TopTasks tasks={ledger()!.topTasks} />
            ) : (
              <Text class="text-xs text-muted-foreground">{t("usage.noData")}</Text>
            )}
            {ledger() ? (
              <View class={embedded() ? "grid grid-cols-2 gap-5" : "gap-3.5"}>
                <SpendBuckets kind="provider" buckets={ledger()!.byProvider} />
                <SpendBuckets kind="project" buckets={ledger()!.byProject} />
              </View>
            ) : null}
          </View>
        )}
      </Scroll>
    </View>
  );
}
