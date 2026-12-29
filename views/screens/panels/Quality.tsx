import { Scroll, Text, View, signal, type JSX, type ViewRef } from "nsh";
import {
  DataTable,
  type DataTableCell,
  type DataTableHeaderCell,
  type DataTableSort,
} from "nsh/base";
import { fmtDate, fmtInt } from "../../format";
import { GLYPH_SIZE, Glyph } from "../../glyph";
import { onPanelLeave } from "../../panels";
import { qualityBusy, qualityError, refreshQuality, snapshot, t } from "../../store";
import type { QualityMetric, QualityRunSummary, QualitySummary, QualityTotals } from "../../types";
import { ActionButton, HintBox, Section, Tip, round, scopedTrack } from "../../ui/kit";
import { Badge, EmptyState, ErrorBanner, Stat } from "../../ui/surfaces";
import { PANEL_SCROLLBAR } from "./parts";

const ZERO_TOTALS: QualityTotals = {
  rounds: 0,
  passedRounds: 0,
  failedRounds: 0,
  rejected: 0,
  claimsTotal: 0,
  claimsPassed: 0,
  claimsFailed: 0,
  unknowns: 0,
  corrections: 0,
  repairs: 0,
  contractFailures: 0,
  unverifiedEvidence: 0,
  passRate: null,
  claimPassRate: null,
  rejectionRate: null,
};

const EMPTY_SUMMARY: QualitySummary = { schema: 1, totals: ZERO_TOTALS, runs: [] };
const DASH = "—";
const RUN_RIGHT_KEYS: readonly string[] = [
  "rounds",
  "passed",
  "claims",
  "rejected",
  "repairs",
  "contract",
  "unverified",
];
const METRIC_RIGHT_KEYS: readonly string[] = [
  "round",
  "result",
  "claims",
  "unknowns",
  "repairs",
  "contract",
  "unverified",
];

const selectedRunKey = signal<string | null>(null);
const runSort = signal<DataTableSort | null>(null);

onPanelLeave("task-quality", () => {
  selectedRunKey.set(null);
  runSort.set(null);
});

const TABLE_CLASSES = () => ({
  root: `w-full min-w-0 overflow-hidden border border-border/60 bg-card/70 ${round("card")}`,
  header: "border-b border-border/60 bg-muted/30",
  headerCell: "px-2.5",
  row: "border-b border-border/50 hover:bg-accent/40",
  rowOdd: "bg-muted/15",
  rowSelected: "bg-primary/15",
  cell: "px-2.5 justify-center",
});

function rateText(rate: number | null): string {
  if (rate === null || !Number.isFinite(rate)) return DASH;
  const rounded = Math.round(rate * 1000) / 10;
  return `${Number.isInteger(rounded) ? rounded.toFixed(0) : rounded.toFixed(1)}%`;
}

function numberText(value: number): string {
  return Number.isInteger(value) ? String(value) : String(Math.round(value * 1000) / 1000);
}

function scoreText(score?: number, threshold?: number): string {
  if (score === undefined && threshold === undefined) return DASH;
  if (score !== undefined && threshold !== undefined) return `${numberText(score)}/${numberText(threshold)}`;
  if (score !== undefined) return numberText(score);
  return `/${numberText(threshold!)}`;
}

function runKey(run: QualityRunSummary): string {
  return `${run.projectId ?? ""}::${run.runId}`;
}

function projectLabel(run: QualityRunSummary): string {
  const id = run.projectId ?? "";
  if (id === "") return DASH;
  const project = snapshot().projects.find((row) => row.id === id);
  return project !== undefined && project.name !== "" ? project.name : id;
}

function metricCheck(metric: QualityMetric): string {
  const parts = [metric.phase ?? "", metric.checkKind ?? ""]
    .map((part) => part.trim())
    .filter((part) => part !== "");
  if (parts.length === 0) return DASH;
  return [...new Set(parts)].join(" · ");
}

function metricReason(metric: QualityMetric): string {
  const parts = [metric.rejectionReason ?? "", metric.stopReason ?? "", metric.errorKind ?? ""]
    .map((part) => part.trim())
    .filter((part) => part !== "");
  if (parts.length === 0) return DASH;
  return [...new Set(parts)].join(" · ");
}

function metricStatusText(metric: QualityMetric): string {
  if (metric.passed) return t("builder.passed");
  if (metric.rejected) return t("chat.reject");
  return t("builder.failed");
}

function MetricStatus(props: { metric: QualityMetric; measure?: (view: ViewRef) => void }) {
  const metric = () => props.metric;
  if (metric().passed) return <Badge tone="ok" icon="Check" text={t("builder.passed")} measure={props.measure} />;
  if (metric().rejected) return <Badge tone="bad" icon="XCircle" text={t("chat.reject")} measure={props.measure} />;
  return <Badge tone="bad" icon="TriangleAlert" text={t("builder.failed")} measure={props.measure} />;
}

function sortRuns(runs: QualityRunSummary[], sort: DataTableSort | null): QualityRunSummary[] {
  if (sort === null) return runs;
  const direction = sort.direction === "descending" ? -1 : 1;
  const rate = (value: number | null): number => (value === null ? -1 : value);
  return [...runs].sort((left, right) => {
    switch (sort.key) {
      case "run":
        return left.runId.localeCompare(right.runId) * direction;
      case "project":
        return (left.projectId ?? "").localeCompare(right.projectId ?? "") * direction;
      case "sources":
        return left.sources.join(",").localeCompare(right.sources.join(",")) * direction;
      case "rounds":
        return (left.totals.rounds - right.totals.rounds) * direction;
      case "passed":
        return (rate(left.totals.passRate) - rate(right.totals.passRate)) * direction;
      case "claims":
        return (rate(left.totals.claimPassRate) - rate(right.totals.claimPassRate)) * direction;
      case "rejected":
        return (left.totals.rejected - right.totals.rejected) * direction;
      case "repairs":
        return (left.totals.repairs - right.totals.repairs) * direction;
      case "contract":
        return (left.totals.contractFailures - right.totals.contractFailures) * direction;
      case "unverified":
        return (left.totals.unverifiedEvidence - right.totals.unverifiedEvidence) * direction;
      default:
        return 0;
    }
  });
}

function renderHeader(
  cell: DataTableHeaderCell,
  rightKeys: readonly string[],
  track: (key: string) => (view: ViewRef) => void,
  prefix: string,
): JSX.Element {
  const end = rightKeys.includes(cell.key);
  return (
    <View ref={track(`${prefix}:header:${cell.key}`)} class={`w-full flex-row items-center gap-1 ${end ? "justify-end" : "justify-start"}`}>
      <Text ref={track(`${prefix}:header-text:${cell.key}`)} class="whitespace-nowrap text-xs font-medium uppercase tracking-wide text-muted-foreground">
        {cell.title}
      </Text>
      {cell.sort === "ascending" ? (
        <Glyph name="ChevronUp" size={GLYPH_SIZE.badge} tone="primary" />
      ) : cell.sort === "descending" ? (
        <Glyph name="ChevronDown" size={GLYPH_SIZE.badge} tone="primary" />
      ) : null}
    </View>
  );
}

function cellText(cell: DataTableCell, rightKeys: readonly string[], monoKeys: readonly string[], mutedKeys: readonly string[]): JSX.Element {
  const end = rightKeys.includes(cell.key);
  const mono = monoKeys.includes(cell.key);
  const muted = mutedKeys.includes(cell.key);
  return (
    <Text
      class={`line-clamp-1 w-full text-xs ${end ? "text-end" : ""} ${mono ? "font-mono tabular-nums" : ""} ${muted ? "text-muted-foreground" : "text-foreground"}`}
    >
      {cell.text}
    </Text>
  );
}

function TotalsGrid(props: { totals: QualityTotals; label: string }) {
  const totals = () => props.totals;
  return (
    <View class="flex-row flex-wrap gap-2" accessibilityLabel={props.label}>
      <Stat
        label={t("builder.rounds")}
        value={fmtInt(totals().rounds)}
        hint={`${t("builder.passed")}: ${fmtInt(totals().passedRounds)} · ${t("builder.failed")}: ${fmtInt(totals().failedRounds)}`}
      />
      <Stat
        label={t("builder.passed")}
        value={rateText(totals().passRate)}
        hint={`${fmtInt(totals().passedRounds)}/${fmtInt(totals().rounds)}`}
      />
      <Stat
        label={t("task.calls")}
        value={rateText(totals().claimPassRate)}
        hint={`${fmtInt(totals().claimsPassed)}/${fmtInt(totals().claimsTotal)}`}
      />
      <Stat
        label={t("chat.reject")}
        value={fmtInt(totals().rejected)}
        hint={rateText(totals().rejectionRate)}
        warn={totals().rejected > 0}
      />
      <Stat label={t("app.viewErrorRetry")} value={fmtInt(totals().repairs)} />
      <Stat
        label={t("asset.contract")}
        value={fmtInt(totals().contractFailures)}
        warn={totals().contractFailures > 0}
      />
      <Stat
        label={t("delegation.unverified")}
        value={fmtInt(totals().unverifiedEvidence)}
        warn={totals().unverifiedEvidence > 0}
      />
      <Stat label={t("project.unknowns")} value={fmtInt(totals().unknowns)} />
    </View>
  );
}

interface RunRow {
  key: string;
  run: string;
  project: string;
  sources: string;
  rounds: string;
  passed: string;
  claims: string;
  rejected: string;
  repairs: string;
  contract: string;
  unverified: string;
}

function runRows(runs: QualityRunSummary[]): RunRow[] {
  return runs.map((run) => {
    const totals = run.totals;
    return {
      key: runKey(run),
      run: run.runId,
      project: projectLabel(run),
      sources: run.sources.length === 0 ? DASH : run.sources.join(" · "),
      rounds: fmtInt(totals.rounds),
      passed: rateText(totals.passRate),
      claims: rateText(totals.claimPassRate),
      rejected: `${fmtInt(totals.rejected)} · ${rateText(totals.rejectionRate)}`,
      repairs: fmtInt(totals.repairs),
      contract: fmtInt(totals.contractFailures),
      unverified: fmtInt(totals.unverifiedEvidence),
    };
  });
}

interface MetricRow {
  key: string;
  round: string;
  source: string;
  check: string;
  status: string;
  result: string;
  claims: string;
  unknowns: string;
  repairs: string;
  contract: string;
  unverified: string;
  updated: string;
  reason: string;
}

function metricRows(metrics: QualityMetric[]): MetricRow[] {
  return metrics.map((metric, index) => ({
    key: `${metric.source}-${metric.runId}-${metric.round}-${metric.attempt}-${index}`,
    round: `#${metric.attempt}`,
    source: metric.source,
    check: metricCheck(metric),
    status: metricStatusText(metric),
    result: scoreText(metric.score, metric.threshold),
    claims: `${metric.claims.passed}/${metric.claims.total}`,
    unknowns: fmtInt(metric.unknowns),
    repairs: fmtInt(metric.repairs),
    contract: fmtInt(metric.contractFailures),
    unverified: fmtInt(metric.unverifiedEvidence),
    updated: fmtDate(metric.timestamp),
    reason: metricReason(metric),
  }));
}

function RunDetail(props: { run: QualityRunSummary }) {
  const track = scopedTrack();
  const run = () => props.run;
  const metrics = () => run().metrics;
  return (
    <View class="gap-2" accessibilityLabel="quality-run-detail">
      <View class="flex-row flex-wrap items-center gap-1.5">
        <Glyph name="Activity" size={GLYPH_SIZE.section} tone="primary" />
        <Text class="text-xs font-semibold uppercase tracking-wide text-muted-foreground">
          {t("usage.task")}
        </Text>
        <Text class="font-mono text-xs text-foreground" accessibilityLabel="quality-run-id">
          {run().runId}
        </Text>
        {run().projectId === undefined || run().projectId === "" ? null : (
          <Badge tone="neutral" text={projectLabel(run())} label="quality-run-project" />
        )}
        {run().sources.map((source) => (
          <Badge tone="neutral" text={source} label={`quality-run-source ${source}`} />
        ))}
      </View>
      <TotalsGrid totals={run().totals} label="quality-run-totals" />
      {metrics().length === 0 ? (
        <View class={`border border-border/60 bg-card/70 px-3 py-2.5 ${round("card")}`} accessibilityLabel="quality-run-metrics-empty">
          <Text class="text-xs text-muted-foreground">{t("common.none")}</Text>
        </View>
      ) : (
        <DataTable<MetricRow>
          accessibilityLabel="quality-metrics-table"
          class="w-full min-w-0"
          style={{ height: Math.max(72, Math.min(220, metrics().length * 30 + 30)) }}
          columns={[
            { key: "round", title: t("builder.rounds"), width: 88, align: "end" },
            { key: "source", title: t("chatGen.sources"), width: 96 },
            { key: "check", title: t("builder.tab.checks"), width: 96 },
            { key: "status", title: t("settings.status"), width: 144 },
            { key: "result", title: t("chat.result"), width: 104, align: "end" },
            { key: "claims", title: t("task.calls"), width: 120, align: "end" },
            { key: "unknowns", title: t("project.unknowns"), width: 112, align: "end" },
            { key: "repairs", title: t("app.viewErrorRetry"), width: 144, align: "end" },
            { key: "contract", title: t("asset.contract"), width: 176, align: "end" },
            { key: "unverified", title: t("delegation.unverified"), width: 136, align: "end" },
            { key: "updated", title: t("settings.updated"), width: 120 },
            { key: "reason", title: t("tui.section.error"), grow: 1, minWidth: 140 },
          ]}
          data={metricRows(metrics())}
          rowHeight={30}
          headerHeight={28}
          rowHeader={false}
          rowSelectable={false}
          columnSelectable={false}
          resizableColumns={false}
          movableColumns={false}
          stripe
          horizontalScrollbar
          classes={TABLE_CLASSES()}
          renderHeaderCell={(cell) => renderHeader(cell, METRIC_RIGHT_KEYS, track, "quality-metrics")}
          renderCell={(cell: DataTableCell) => {
            const metric = metrics()[cell.row];
            if (metric === undefined) {
              return <Text class="text-xs text-muted-foreground">{cell.text}</Text>;
            }
            if (cell.key === "status") {
              return (
                <View ref={track(`quality-metrics:${cell.row}:status`)} class="w-full min-w-0 flex-row items-center">
                  <MetricStatus metric={metric} measure={track(`quality-metrics:${cell.row}:status-badge`)} />
                </View>
              );
            }
            if (cell.key === "reason") {
              const value = metricReason(metric);
              return (
                <Tip tip={<HintBox text={value} wide />} class="min-w-0 w-full">
                  <Text class="line-clamp-1 font-mono text-xs text-muted-foreground">{value}</Text>
                </Tip>
              );
            }
            return cellText(
              cell,
              METRIC_RIGHT_KEYS,
              ["round", "result", "claims", "unknowns", "repairs", "contract", "unverified", "updated"],
              ["source", "check", "updated"],
            );
          }}
        />
      )}
    </View>
  );
}

/**
 * Prompt-quality metrics: the totals and rates, the runs table and the selected run's metrics by
 * round/check. The snapshot already carries the summary; Refresh asks the shell for a fresh one.
 */
export function Quality() {
  const track = scopedTrack();
  const summary = (): QualitySummary => snapshot().quality ?? EMPTY_SUMMARY;
  const totals = () => summary().totals;
  const runs = () => summary().runs;
  const sortedRuns = (): QualityRunSummary[] => sortRuns(runs(), runSort());
  const activeRun = (): QualityRunSummary | null => {
    const list = sortedRuns();
    if (list.length === 0) return null;
    const chosen = selectedRunKey();
    const selected = chosen === null ? undefined : list.find((run) => runKey(run) === chosen);
    return selected ?? list[0] ?? null;
  };
  const selectedIndex = (): number => {
    const active = activeRun();
    if (active === null) return -1;
    const activeKey = runKey(active);
    return sortedRuns().findIndex((run) => runKey(run) === activeKey);
  };
  const refresh = () => refreshQuality();

  return (
    <Scroll
      class="min-h-0 flex-1 overflow-hidden"
      contentClass="gap-3 p-3"
      scrollbar={PANEL_SCROLLBAR}
      accessibilityLabel="panel-body-quality"
    >
      <View class="flex-row flex-wrap items-center justify-between gap-2" accessibilityLabel="quality-toolbar">
        <Section icon="Gauge" text={t("ux.rebuild.metrics")} />
        <ActionButton
          icon="RefreshCw"
          label={t("runtime.refresh")}
          accessibilityLabel="quality-refresh"
          small
          disabled={qualityBusy()}
          onPress={refresh}
        />
      </View>
      {qualityError() === null ? null : (
        <ErrorBanner compact text={qualityError() ?? ""} label="quality-error" />
      )}
      {qualityBusy() ? (
        <Text accessibilityLabel="quality-loading" class="text-xs text-muted-foreground">
          {t("tui.loading")}
        </Text>
      ) : null}
      {runs().length === 0 ? (
        qualityBusy() ? (
          <View
            class={`w-full items-center gap-2 border border-border/60 bg-card/40 p-6 ${round("card")}`}
            accessibilityLabel="quality-loading-empty"
          >
            <Glyph name="Loader2" size={GLYPH_SIZE.empty} tone="neutral" />
            <Text class="text-sm text-muted-foreground">{t("tui.loading")}</Text>
          </View>
        ) : (
          <EmptyState icon="Gauge" text={t("trace.empty")} label="quality-empty" />
        )
      ) : (
        <View class="gap-3" accessibilityLabel="quality-content">
          <TotalsGrid totals={totals()} label="quality-totals" />
          <DataTable<RunRow>
            accessibilityLabel="quality-runs-table"
            class="w-full min-w-0"
            style={{ height: Math.max(72, Math.min(220, sortedRuns().length * 32 + 30)) }}
            columns={[
              { key: "run", title: t("usage.task"), grow: 1, minWidth: 128, sortable: true },
              { key: "project", title: t("usage.project"), width: 128, sortable: true },
              { key: "sources", title: t("chatGen.sources"), width: 128, sortable: true },
              { key: "rounds", title: t("builder.rounds"), width: 120, align: "end", sortable: true },
              { key: "passed", title: t("builder.passed"), width: 128, align: "end", sortable: true },
              { key: "claims", title: t("task.calls"), width: 152, align: "end", sortable: true },
              { key: "rejected", title: t("chat.reject"), width: 128, align: "end", sortable: true },
              { key: "repairs", title: t("app.viewErrorRetry"), width: 176, align: "end", sortable: true },
              { key: "contract", title: t("asset.contract"), width: 216, align: "end", sortable: true },
              { key: "unverified", title: t("delegation.unverified"), width: 168, align: "end", sortable: true },
            ]}
            data={runRows(sortedRuns())}
            sort={runSort()}
            onSortChange={(event) => runSort.set(event.sort)}
            selection={{ row: selectedIndex() < 0 ? null : selectedIndex() }}
            onRowPress={(event) => {
              const run = sortedRuns()[event.row];
              if (run !== undefined) selectedRunKey.set(runKey(run));
            }}
            rowHeight={32}
            headerHeight={28}
            rowHeader={false}
            columnSelectable={false}
            resizableColumns={false}
            movableColumns={false}
            stripe
            horizontalScrollbar
            classes={TABLE_CLASSES()}
            renderHeaderCell={(cell) => renderHeader(cell, RUN_RIGHT_KEYS, track, "quality-runs")}
            renderCell={(cell: DataTableCell) =>
              cellText(
                cell,
                RUN_RIGHT_KEYS,
                ["run", "rounds", "passed", "claims", "rejected", "repairs", "contract", "unverified"],
                ["project", "sources"],
              )
            }
          />
          {activeRun() === null ? null : <RunDetail run={activeRun()!} />}
        </View>
      )}
    </Scroll>
  );
}
