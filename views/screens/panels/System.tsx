import { platform, Scroll, signal, Text, token, View, type ViewRef } from "nsh";
import {
  Button,
  DataTable,
  Progress,
  Tab,
  Tabs,
  Toolbar,
  ToolbarGroup,
  type DataTableCell,
  type DataTableColumn,
  type DataTableHeaderCell,
  type DataTableSort,
} from "nsh/base";
import { Area, Grid, Line, Plot, PlotAxis, Rule } from "nsh/base/plot";
import { GLYPH_SIZE, Glyph, type ColorToken } from "../../glyph";
import type { IconName } from "../../icons";
import { onPanelLeave } from "../../panels";
import { openPluginsPage, pluginList, pluginUsage, refreshPlugins, type PluginServiceUsage } from "../../plugins";
import { animated, snapshot, t } from "../../store";
import {
  gpuInfoParts,
  gpuMemory,
  gpuName,
  gpuText,
  isMacPlatform,
  isSystemNumber,
  isWindowsPlatform,
  metricLimits,
  refreshSystem,
  systemFixed,
  systemPaused,
  systemProbe,
  systemSeries,
  systemValues,
  type SystemGpu,
  type SystemProcess,
} from "../../system-probes";
import { NumberStepField } from "../../ui/inputs";
import { DISABLED, FOCUS, fullTip, HintBox, InfoHint, measureViews, round, scopedTrack, Section, Tip } from "../../ui/kit";
import { Badge, EmptyState } from "../../ui/surfaces";
import { PANEL_SCROLLBAR } from "./parts";

export const metricViews: Record<string, ViewRef> = {};
export const selectedProcess = signal<number | null>(null);
export const processMemoryColumnClass = "min-w-0 max-w-full flex-1 truncate";

const activeTab = signal<"metrics" | "processes">("metrics");
const expandedMetrics = signal<Record<string, boolean>>({});
const processSort = signal<DataTableSort | null>({ key: "memory", direction: "descending" });

onPanelLeave("system", () => {
  activeTab.set("metrics");
  selectedProcess.set(null);
});

const clamp = (n: number): number => Math.max(0, Math.min(100, n));
const mb = (n: number | null | undefined): string =>
  isSystemNumber(n) ? (n >= 1024 ? `${(n / 1024).toFixed(1)} GB` : `${Math.round(n)} MB`) : "—";
const gb = (n: number | null | undefined): string =>
  isSystemNumber(n) ? `${(n / 1073741824).toFixed(1)} GB` : "—";
const resource = (key: string, values: Record<string, string | number> = {}): string =>
  t(`resource.${key}`).replace(/\{(\w+)\}/g, (match, name: string) => String(values[name] ?? match));
const vramLabel = (): string => t("integrations.local.vram");

const gpuMetaParts = (gpu: SystemGpu): string[] => {
  const name = gpuName(gpu).toLowerCase();
  return gpuInfoParts(gpu).filter((part) => name === "" || part.toLowerCase() !== name);
};

const gpuDetailParts = (gpu: SystemGpu): string[] => {
  const name = gpuName(gpu).toLowerCase();
  const backend = gpuText(gpu.backend).toLowerCase();
  return gpuInfoParts(gpu).filter((part) => {
    const lower = part.toLowerCase();
    return (name === "" || lower !== name) && (backend === "" || lower !== backend);
  });
};

const gpuMemoryFields = (gpu: SystemGpu): { key: "total" | "used" | "free"; label: string; value: string }[] => {
  const memory = gpuMemory(gpu);
  return [
    { key: "total", label: t("assets.gpu.total"), value: gb(memory.total) },
    { key: "used", label: t("assets.gpu.used"), value: gb(memory.used) },
    { key: "free", label: t("assets.gpu.free"), value: gb(memory.free) },
  ];
};

function GpuMemoryFields(props: { gpu: SystemGpu; index: number }) {
  return (
    <View class="grid grid-cols-3 gap-3" accessibilityLabel={`system-gpu-${props.index}-memory-fields`}>
      {gpuMemoryFields(props.gpu).map((field) => (
        <View>
          <Text class="text-xs text-muted-foreground">{field.label}</Text>
          <Text accessibilityLabel={`system-gpu-${props.index}-memory-${field.key}`} class="font-mono text-xs tabular-nums text-foreground">{field.value}</Text>
        </View>
      ))}
    </View>
  );
}

interface TelemetryPoint { index: number; value: number; label: string; }

/** Native telemetry plot (`Plot` + `Grid` + `PlotAxis` + `Area` + `Line` + `Rule` + `PlotLabel`). */
export function Sparkline(props: { values: number[]; accent: ColorToken; id: string; warnAt?: number }) {
  const hovered = signal<TelemetryPoint | null>(null);
  const points = (): TelemetryPoint[] => {
    const raw = systemValues(props.values);
    const norm = raw.length === 0 ? [0, 0] : raw.length === 1 ? [raw[0]!, raw[0]!] : raw;
    return norm.map((value, index) => ({
      index,
      value: clamp(value),
      label: norm.length <= 2 ? (index === 0 ? "-2s" : "0s") : index === norm.length - 1 ? "0s" : `-${(norm.length - 1 - index) * 2}s`,
    }));
  };
  const peakPoint = (): TelemetryPoint => points().reduce((best, p) => (p.value >= best.value ? p : best), points()[0]!);
  const accent = (): string => token(props.accent);
  const lastIndex = (): number => Math.max(1, points().length - 1);
  return (
    <Plot
      data={points()}
      x="index"
      y="value"
      xScale={{ type: "linear", domain: [0, lastIndex()] }}
      yScale={{ type: "linear", domain: [0, 100] }}
      accessibilityLabel={`${props.id}-sparkline`}
      accessibilityValue={{ text: hovered() ? `${hovered()!.label}: ${hovered()!.value.toFixed(1)}%` : `${peakPoint().value.toFixed(0)}%` }}
      onHoverChange={({ index }) => hovered.set(index === null ? null : (points()[index] ?? null))}
      tooltipContent={hovered() ? (
        <View class={`border border-border bg-popover px-2 py-1 shadow-md ${round("control")}`}>
          <Text class="font-mono text-xs tabular-nums text-popover-foreground">{`${hovered()!.label} · ${hovered()!.value.toFixed(1)}%`}</Text>
        </View>
      ) : undefined}
      crossLineClass="w-px bg-foreground/40"
      dotClass="size-2 rounded-full border border-background bg-foreground"
      class="mb-7 ml-7 h-20"
    >
      <Grid y={[0, 50, 100]} style={{ stroke: token("border") }} />
      <Area y1="value" y0={0} curve="natural" style={{ fill: `color-mix(in srgb, ${accent()} 14%, transparent)`, stroke: "none" }} />
      <Line y="value" curve="natural" style={{ stroke: accent(), strokeWidth: 1.75 }} />
      <Rule
        base={0}
        value={(d: TelemetryPoint) => (d.index === peakPoint().index ? d.value : (undefined as unknown as number))}
        style={{ stroke: accent(), strokeWidth: 1, strokeDasharray: "2,2" }}
      />
      <PlotAxis placement="left" tickValues={[0, 50, 100]} format={(v) => `${Math.round(v)}%`} labelClass="pr-1.5 font-mono text-xs tabular-nums text-muted-foreground" />
      <PlotAxis placement="bottom" tickValues={[0, lastIndex()]} format={(v) => (v <= 0 ? points()[0]?.label ?? "-2s" : "0s")} labelClass="pt-1 font-mono text-xs tabular-nums text-muted-foreground" />
    </Plot>
  );
}

export function MetricCard(props: {
  icon: IconName; label: string; accent: ColorToken; testId: string;
  value: string; percent: number | null; sub: string; values?: number[];
  parts?: { label: string; value: string }[];
}) {
  const track = measureViews(metricViews);
  const open = (): boolean => expandedMetrics()[props.testId] ?? false;
  const toggle = (): void => expandedMetrics.set({ ...expandedMetrics(), [props.testId]: !open() });
  const series = (): number[] => systemValues(props.values ?? systemSeries()[props.testId] ?? []);
  const peak = (): number | null => (series().length ? Math.max(...series()) : props.percent);
  const mean = (): number | null => (series().length ? series().reduce((a, b) => a + b, 0) / series().length : props.percent);
  const trend = (): number | null => {
    const values = series();
    if (values.length > 1) return values.at(-1)! - values.at(-2)!;
    return props.percent !== null && values.length === 1 ? 0 : null;
  };
  const limits = () => metricLimits()[props.testId] ?? { warn: 75, error: 90 };
  const tone = (): string =>
    (props.percent ?? 0) >= limits().error ? token("destructive") : (props.percent ?? 0) >= limits().warn ? token("warning") : token("success");
  const indicatorColor = () =>
    (props.percent ?? 0) >= limits().error ? token("destructive") : (props.percent ?? 0) >= limits().warn ? token("warning") : token(props.accent);
  const stats = (): [string, number | null][] => [
    [resource("max"), peak()],
    [resource("mean"), mean()],
    [resource("peakLabel"), peak()],
  ];
  const drafts = signal<{ warn?: number | null; error?: number | null }>({});
  const applyLimit = (key: "warn" | "error", val: number | null): void => {
    if (val === null) { drafts.set({ ...drafts(), [key]: null }); return; }
    drafts.set({ ...drafts(), [key]: undefined });
    metricLimits.set({ ...metricLimits(), [props.testId]: { ...limits(), [key]: Math.max(1, Math.min(100, Math.round(val))) } });
  };

  return (
    <View class={`min-w-0 shrink-0 overflow-hidden border border-border/60 bg-card/70 hover:border-border ${round("card")}`} accessibilityLabel={props.testId}>
      <Button
        class={`w-full flex-row items-start gap-2.5 px-4 py-3 hover:bg-accent/25 ${FOCUS} ${DISABLED} ${round("card")}`}
        accessibilityLabel={`${props.testId}-toggle`}
        onPress={toggle}
      >
        <View class="pt-0.5"><Glyph name={props.icon} size={14} color={props.accent} /></View>
        <View class="min-w-0 flex-1 gap-0.5">
          <Text ref={track(`${props.testId}-label`)} class="line-clamp-1 text-xs font-medium uppercase tracking-wide text-muted-foreground">
            {props.label}
          </Text>
          <Text ref={track(`${props.testId}-value`)} class="text-xl font-semibold tracking-tight tabular-nums text-foreground">
            {props.value}
          </Text>
        </View>
        <View class="flex-row items-center gap-1 pt-0.5" accessibilityLabel={`${props.testId}-trend`}>
          {trend() === null ? (
            <Text class="font-mono text-xs tabular-nums text-muted-foreground">—</Text>
          ) : (
            <>
              <Glyph name={trend()! >= 0 ? "ArrowUpRight" : "ArrowDownRight"} size={12} tint={tone()} />
              <Text class="font-mono text-xs tabular-nums" style={{ color: tone() }}>{systemFixed(Math.abs(trend()!))}</Text>
            </>
          )}
          <Glyph name={open() ? "ChevronDown" : "ChevronRight"} size={12} tone="neutral" />
        </View>
      </Button>

      <View class="px-4"><Sparkline values={series()} accent={props.accent} id={props.testId} warnAt={limits().warn} /></View>

      <View ref={track(`${props.testId}-track`)} class="px-4 pt-2">
        {props.percent === null ? (
          <Progress accessibilityLabel={`${props.testId}-empty`} value={0} trackClass="h-1.5 w-full overflow-hidden rounded-full bg-muted" indicatorClass="h-1.5 rounded-full bg-muted" />
        ) : (
          <View ref={track(`${props.testId}-bar`)} accessibilityLabel={`${props.testId}-bar`} class="w-full">
            <Progress
              accessibilityLabel={`${props.testId}-progress`}
              value={clamp(props.percent)}
              trackClass="h-1.5 w-full overflow-hidden rounded-full bg-muted"
              indicatorClass="h-1.5 rounded-full bg-primary"
              indicatorStyle={{ backgroundColor: indicatorColor() }}
            />
          </View>
        )}
      </View>

      <View class="flex-row items-baseline justify-between gap-2 px-4 pt-2.5 pb-3.5">
        <Text class="min-w-0 flex-1 text-xs tabular-nums text-muted-foreground">{props.sub}</Text>
        <Text class="shrink-0 font-mono text-xs tabular-nums text-muted-foreground">{peak() === null ? "—" : resource("peak", { n: peak()!.toFixed(0) })}</Text>
      </View>

      {open() ? (
        <View class="gap-3 border-t border-border/50 bg-background/40 px-4 py-3" accessibilityLabel={`${props.testId}-details`}>
          {props.parts !== undefined && props.parts.length > 0 ? (
            <View class="grid grid-cols-2 gap-3" accessibilityLabel={`${props.testId}-breakdown`}>
              {props.parts.map((part) => (
                <View>
                  <Text class="text-xs text-muted-foreground">{part.label}</Text>
                  <Text class="font-mono text-xs tabular-nums text-foreground">{part.value}</Text>
                </View>
              ))}
            </View>
          ) : null}
          <View class="grid grid-cols-3 gap-3">
            {stats().map(([label, value]) => (
              <View>
                <Text class="text-xs text-muted-foreground">{label}</Text>
                <Text class="font-mono text-xs tabular-nums text-foreground">{value === null ? "—" : `${systemFixed(value)}%`}</Text>
              </View>
            ))}
          </View>
          <View class="gap-2.5">
            {(["warn", "error"] as const).map((key) => (
              <View class="flex-row items-center justify-between gap-3">
                <Text class="min-w-0 flex-1 text-xs text-muted-foreground">{resource(key)}</Text>
                <NumberStepField
                  accessibilityLabel={resource(`${key}Aria`, { label: props.label })}
                  min={1} max={100} step={5} widthClass="w-28 shrink-0"
                  value={drafts()[key] !== undefined ? drafts()[key]! : limits()[key]}
                  onChange={(val) => applyLimit(key, val)}
                  onBlur={() => { if (drafts()[key] === null) drafts.set({ ...drafts(), [key]: undefined }); }}
                  onSubmit={(val) => applyLimit(key, val)}
                />
              </View>
            ))}
          </View>
        </View>
      ) : null}
    </View>
  );
}

export function GroupBar(props: { processes: SystemProcess[] }) {
  const groups = () => {
    const map = new Map<string, number>();
    for (const p of props.processes) {
      if (isSystemNumber(p.memoryMb)) map.set(p.kind, (map.get(p.kind) ?? 0) + p.memoryMb);
    }
    return [...map.entries()].sort((a, b) => b[1] - a[1]);
  };
  const color = (i: number): string => token(`chart-${(i % 6) + 1}` as ColorToken);
  const total = (): number => groups().reduce((sum, [, v]) => sum + v, 0) || 1;
  return (
    <View class="gap-1.5" accessibilityLabel="system-groups">
      <View class="h-1.5 flex-row overflow-hidden rounded-full bg-muted">
        {groups().map(([kind, value], i) => (
          <View accessibilityLabel={`system-group-${kind}`} style={{ width: `${(value / total()) * 100}%`, height: "100%", backgroundColor: color(i) }} />
        ))}
      </View>
      <View class="flex-row flex-wrap gap-x-3 gap-y-1">
        {groups().map(([kind, value], i) => (
          <View class="flex-row items-center gap-1">
            <View class={`size-1.5 ${round("chip")}`} style={{ backgroundColor: color(i) }} />
            <Text class="text-xs tabular-nums text-muted-foreground">{`${kind} · ${mb(value)}`}</Text>
          </View>
        ))}
      </View>
    </View>
  );
}

interface ProcessTableRow { name: string; cpu: string; memory: string; vram: string; }

function sortProcesses(list: SystemProcess[], sort: DataTableSort | null): SystemProcess[] {
  const key = sort?.key ?? "memory";
  const dir = sort?.direction === "ascending" ? 1 : -1;
  return [...list].sort((a, b) => {
    if (key === "name") return a.name.localeCompare(b.name) * dir;
    if (key === "status") return (a.origin ?? a.kind).localeCompare(b.origin ?? b.kind) * dir;
    if (key === "pid") return (a.pid - b.pid) * dir;
    if (key === "cpu") return ((a.cpu ?? -1) - (b.cpu ?? -1)) * dir;
    if (key === "vram") return ((a.gpuMb ?? -1) - (b.gpuMb ?? -1)) * dir;
    return ((a.memoryMb ?? -1) - (b.memoryMb ?? -1)) * dir;
  });
}

function cycleProcessSort(key: string): void {
  const current = processSort();
  if (current === null || current.key !== key) processSort.set({ key, direction: "ascending" });
  else if (current.direction === "ascending") processSort.set({ key, direction: "descending" });
  else processSort.set(null);
}

/** Native `DataTable` of active local engine processes; 4 localized columns fit the default dock. */
export function ProcessTable(props: { processes: SystemProcess[] }) {
  const track = scopedTrack();
  const rows = (): SystemProcess[] => sortProcesses(props.processes, processSort());
  const tableData = (): ProcessTableRow[] => rows().map((p) => ({
    name: p.name,
    cpu: `${systemFixed(p.cpu)}%`,
    memory: mb(p.memoryMb),
    vram: isSystemNumber(p.gpuMb) && p.gpuMb > 0 ? mb(p.gpuMb) : "—",
  }));
  const selectedIndex = (): number | null => {
    const pid = selectedProcess();
    if (pid === null) return null;
    const idx = rows().findIndex((p) => p.pid === pid);
    return idx >= 0 ? idx : null;
  };
  const activeProc = (): SystemProcess | undefined => rows().find((p) => p.pid === selectedProcess());
  const toggleProc = (p: SystemProcess) => selectedProcess.set(selectedProcess() === p.pid ? null : p.pid);
  /** Per-process GPU memory comes from DRM fdinfo on Linux; unified-memory adapters do not attribute it. */
  const showVram = (): boolean => {
    const probe = systemProbe();
    if (isMacPlatform(platform.os, probe?.platform) || isWindowsPlatform(platform.os, probe?.platform)) return false;
    return !(probe?.gpus ?? []).some((gpu) => gpu.unified === true);
  };
  const columns = (): DataTableColumn[] => {
    const list: DataTableColumn[] = [
      { key: "name", title: resource("process"), grow: 1, width: 84, minWidth: 84 },
      { key: "cpu", title: "CPU", width: 56, align: "end" },
      { key: "memory", title: resource("memoryHeader"), width: 90, minWidth: 56, maxWidth: 120, align: "end" },
    ];
    if (showVram()) list.push({ key: "vram", title: t("integrations.local.vram"), width: 58, align: "end" });
    return list;
  };

  return (
    <View class="gap-2.5" accessibilityLabel="system-processes">
      {rows().length === 0 ? (
        <View class={`border border-border/60 bg-card/70 px-4 py-4 ${round("card")}`}>
          <Text class="text-center text-xs text-muted-foreground">{resource("noProcess")}</Text>
        </View>
      ) : (
        <DataTable<ProcessTableRow>
          accessibilityLabel="system-processes-table"
          class="w-full min-w-0"
          style={{ height: Math.max(96, Math.min(340, rows().length * 36 + 32)) }}
          columns={columns()}
          data={tableData()}
          sort={processSort()}
          selection={{ row: selectedIndex() }}
          onSelectionChange={(e) => { if (typeof e.selection?.row === "number" && rows()[e.selection.row]) selectedProcess.set(rows()[e.selection.row]!.pid); }}
          onRowPress={(e) => { if (rows()[e.row]) toggleProc(rows()[e.row]!); }}
          rowHeight={36} headerHeight={30} rowHeader={false} columnSelectable={false} resizableColumns={false} movableColumns={false} stripe
          classes={{
            root: `overflow-hidden border border-border/60 bg-card/70 ${round("card")}`,
            header: "border-b border-border/60 bg-muted/30", headerCell: "px-1",
            row: "border-b border-border/50 hover:bg-accent/40", rowOdd: "bg-muted/15", rowSelected: "bg-primary/15", cell: "px-1 justify-center",
          }}
          renderHeaderCell={(cell: DataTableHeaderCell) => {
            const right = cell.key === "cpu" || cell.key === "memory" || cell.key === "vram";
            const current = processSort();
            const active = current?.key === cell.key;
            const headerText = `${cell.key === "memory" ? `${processMemoryColumnClass} text-end` : "whitespace-nowrap"} text-xs font-medium uppercase tracking-wide ${active ? "text-foreground" : "text-muted-foreground"}`;
            const button = (
              <Button
                ref={track(`system-process:header:${cell.key}`)}
                accessibilityLabel={cell.title}
                onPress={() => cycleProcessSort(cell.key)}
                class={`w-full min-w-0 flex-row items-center gap-1 hover:bg-accent/40 hover:text-foreground ${FOCUS} ${round("chip")} ${right ? "justify-end" : "justify-start"}`}
              >
                <Text ref={track(`system-process:header-text:${cell.key}`)} class={headerText}>{cell.title}</Text>
                {active && current?.direction === "ascending" ? <Glyph name="ChevronUp" size={GLYPH_SIZE.badge} tone="primary" /> : active && current?.direction === "descending" ? <Glyph name="ChevronDown" size={GLYPH_SIZE.badge} tone="primary" /> : null}
              </Button>
            );
            return cell.key === "memory" ? <Tip tip={fullTip(cell.title)} class="w-full min-w-0">{button}</Tip> : button;
          }}
          renderCell={(cell: DataTableCell) => {
            const p = rows()[cell.row];
            if (!p) return <Text class="text-xs text-muted-foreground">{cell.text}</Text>;
            if (cell.key === "name") {
              return (
                <Tip tip={p.command ? fullTip(`${p.name} — ${p.command}`) : undefined} class="w-full min-w-0">
                  <Button accessibilityLabel={`system-process-${p.pid}`} selected={selectedProcess() === p.pid} onPress={() => toggleProc(p)} class={`w-full min-w-0 flex-row items-center gap-1.5 text-start ${FOCUS} ${round("chip")}`}>
                    <View class="size-1.5 shrink-0 rounded-full" style={{ backgroundColor: p.origin === "service" ? token("warning") : token("primary") }} />
                    <Text class="min-w-0 flex-1 truncate text-xs font-medium text-foreground">{p.name}</Text>
                  </Button>
                </Tip>
              );
            }
            const cellClass = `w-full ${cell.key === "memory" ? processMemoryColumnClass : "whitespace-nowrap"} text-end font-mono text-xs tabular-nums ${cell.key === "vram" ? "text-muted-foreground" : "text-foreground"}`;
            const text = (
              <Text
                ref={track(`system-process:${cell.row}:${cell.key}`)}
                accessibilityLabel={cell.key === "vram" && isSystemNumber(p.gpuMb) && p.gpuMb > 0 ? `system-process-gpu-${p.pid}` : undefined}
                class={cellClass}
              >
                {cell.text}
              </Text>
            );
            return cell.key === "memory" ? <Tip tip={fullTip(cell.text)} class="w-full min-w-0">{text}</Tip> : text;
          }}
        />
      )}
      {activeProc() ? (
        <View class={`gap-1.5 border border-border/60 bg-background/50 px-3.5 py-2.5 ${round("control")}`} accessibilityLabel={`system-process-detail-${activeProc()!.pid}`}>
          <View class="flex-row items-center justify-between gap-2">
            <View class="min-w-0 flex-1 flex-row items-center gap-2">
              <Text class="min-w-0 truncate text-xs font-medium text-foreground">{activeProc()!.name}</Text>
              <Badge text={activeProc()!.kind} tone={activeProc()!.origin === "service" ? "warn" : "info"} />
            </View>
            <Text class="shrink-0 font-mono text-xs tabular-nums text-muted-foreground">
              {`PID ${activeProc()!.pid}`}
            </Text>
          </View>
          <Text class="font-mono text-xs tabular-nums text-muted-foreground">
            {`CPU ${systemFixed(activeProc()!.cpu)}% · ${mb(activeProc()!.memoryMb)}${isSystemNumber(activeProc()!.gpuMb) && activeProc()!.gpuMb! > 0 ? ` · VRAM ${mb(activeProc()!.gpuMb)}` : ""}`}
          </Text>
          {activeProc()!.command ? (
            <Tip tip={fullTip(activeProc()!.command!)} class="min-w-0">
              <Text class="truncate font-mono text-xs text-muted-foreground">{activeProc()!.command}</Text>
            </Tip>
          ) : null}
        </View>
      ) : null}
    </View>
  );
}

interface PluginCardRow { id: string; name: string; version: string; running: boolean; count: number; cpu: number; memoryMb: number; services: PluginServiceUsage[]; }

function pluginRows(): PluginCardRow[] {
  const usageMap = pluginUsage();
  const list = pluginList();
  const enabled = (list.length > 0 ? list : (snapshot().plugins ?? [])).filter((p) => p.enabled);
  const rows: PluginCardRow[] = [];
  const seen = new Set<string>();
  const pushRow = (id: string, name: string, version: string, running: boolean, count: number, baseCpu: number, baseMem: number, services: PluginServiceUsage[]) => {
    rows.push({
      id, name, version, running, count, services,
      cpu: baseCpu + services.reduce((s, sv) => s + sv.cpu, 0),
      memoryMb: baseMem + services.reduce((s, sv) => s + sv.memoryMb, 0),
    });
  };
  for (const plugin of enabled) {
    const u = usageMap[plugin.id];
    if (u === undefined && list.length === 0) continue;
    seen.add(plugin.id);
    pushRow(plugin.id, plugin.name, plugin.version, u?.running === true, u?.usage?.count ?? 0, u?.usage?.cpu ?? 0, u?.usage?.memoryMb ?? 0, u?.services ?? []);
  }
  for (const [id, u] of Object.entries(usageMap)) {
    if (!seen.has(id)) pushRow(id, id, "", u.running, u.usage?.count ?? 0, u.usage?.cpu ?? 0, u.usage?.memoryMb ?? 0, u.services ?? []);
  }
  return rows;
}

export function System(props?: { embedded?: boolean }) {
  openPluginsPage();

  const embedded = () => props?.embedded === true;
  const macos = (): boolean => platform.os === "macos" || isMacPlatform(systemProbe()?.platform);
  const noGpuText = (): string => macos() || isWindowsPlatform(platform.os, systemProbe()?.platform)
    ? t("tui.settings.gpuNone")
    : resource("noGpu");
  const cpu = () => systemProbe()?.cpu?.usage;
  const loadText = (): string => {
    const load = systemProbe()?.cpu?.load;
    const known = (load ?? []).filter(isSystemNumber);
    return known.length === 0 ? "—" : known.map((n) => systemFixed(n, 2)).join(" · ");
  };
  const memory = () => systemProbe()?.memory;
  const memoryData = (): { used: number | null; total: number; free: number | null; app: number | null; wired: number | null; compressed: number | null } | null => {
    const current = memory();
    if (!current || !isSystemNumber(current.total) || current.total <= 0) return null;
    return {
      used: isSystemNumber(current.used) ? current.used : null,
      total: current.total,
      free: isSystemNumber(current.free) ? current.free : null,
      app: isSystemNumber(current.app) ? current.app : null,
      wired: isSystemNumber(current.wired) ? current.wired : null,
      compressed: isSystemNumber(current.compressed) ? current.compressed : null,
    };
  };
  const memoryParts = (): { label: string; value: string }[] | undefined => {
    const current = memoryData();
    if (!current || current.app === null || current.wired === null || current.compressed === null) return undefined;
    return [
      { label: t("resource.memoryApps"), value: gb(current.app) },
      { label: t("resource.memorySystem"), value: gb(current.wired) },
      { label: t("resource.memoryCompressed"), value: gb(current.compressed) },
      { label: t("resource.memoryFree"), value: gb(current.free) },
    ];
  };
  const memoryPercent = (): number | null => {
    const current = memoryData();
    return current && current.used !== null ? (current.used / current.total) * 100 : null;
  };
  const processes = () => systemProbe()?.processes ?? [];
  const self = () => systemProbe()?.self;
  const plugins = () => pluginRows();
  const docker = () => snapshot().workspaceChoices?.docker;
  const dockerServices = () => plugins().flatMap((pl) => pl.services.filter((s) => s.kind === "docker").map((service) => ({ plugin: pl.name, service })));
  const pause = () => {
    systemPaused.set(!systemPaused());
    if (!systemPaused()) { refreshSystem(); refreshPlugins(); }
  };
  const refreshAll = () => { refreshSystem(); refreshPlugins(); };

  return (
    <View class="min-h-0 flex-1" accessibilityLabel="panel-body-system">
      <View class={`border-b border-border/60 ${embedded() ? "px-6 py-3" : "px-4 py-3"}`} accessibilityLabel="system-header">
        <View class="flex-row flex-wrap items-center justify-between gap-2">
          <View class="min-w-0 flex-1 gap-0.5">
            <View class="min-w-0 flex-row items-center gap-1.5">
              <Text class="text-sm font-semibold text-foreground">{resource("title")}</Text>
              <InfoHint label={resource("title")} text={resource("hint")} />
            </View>
            <Tip tip={systemProbe()?.hostname ? <HintBox text={systemProbe()!.hostname!} /> : undefined} class="min-w-0">
              <View class="min-w-0 flex-row items-center gap-2">
                <View class="size-2 shrink-0 rounded-full" style={{ backgroundColor: systemPaused() ? token("warning") : token("success") }} />
                <Text class="min-w-0 flex-1 truncate text-xs font-medium tabular-nums text-muted-foreground">
                  {`${systemPaused() ? resource("paused") : `${resource("live")} · 2 s`}${systemProbe()?.hostname ? ` · ${systemProbe()!.hostname}` : ""}`}
                </Text>
              </View>
            </Tip>
          </View>
          <Toolbar accessibilityLabel="system-toolbar" class="shrink-0 flex-row items-center gap-1">
            <ToolbarGroup class="flex-row items-center gap-0.5">
              <Tip tip={<HintBox text={systemPaused() ? resource("resume") : resource("pause")} />}>
                <Button class={`size-7 items-center justify-center hover:bg-accent ${FOCUS} ${DISABLED} ${round("control")}`} accessibilityLabel={systemPaused() ? resource("resume") : resource("pause")} onPress={pause}>
                  <Glyph name={systemPaused() ? "Play" : "Pause"} size={13} color="foreground" />
                </Button>
              </Tip>
              <Tip tip={<HintBox text={resource("refreshNow")} />}>
                <Button class={`size-7 items-center justify-center hover:bg-accent ${FOCUS} ${DISABLED} ${round("control")}`} accessibilityLabel={resource("refreshNow")} onPress={refreshAll}>
                  <Glyph name="RefreshCw" size={13} color="foreground" />
                </Button>
              </Tip>
            </ToolbarGroup>
          </Toolbar>
        </View>
      </View>

      {!systemProbe() ? (
        <View class={embedded() ? "p-6" : "p-4"}><EmptyState icon="Activity" text={resource("reading")} label="system-reading" /></View>
      ) : (
        <View class="min-h-0 flex-1">
          <View class={`border-b border-border/60 ${embedded() ? "px-6 py-2.5" : "px-4 py-2.5"}`}>
            <Tabs orientation="horizontal" accessibilityLabel="system-tabs" class={`flex-row flex-wrap items-center gap-1 bg-muted/60 p-0.5 ${round("control")} ${embedded() ? "max-w-xs" : ""}`} indicatorClass={`inset-y-0.5 bg-background shadow-sm ${round("chip")}`}>
              {(["metrics", "processes"] as const).map((tabKey) => {
                const selected = () => activeTab() === tabKey;
                const label = tabKey === "metrics" ? t("ux.rebuild.metrics") : t("ux.rebuild.processes");
                const count = tabKey === "processes" ? ` (${processes().length})` : "";
                return (
                  <Tab accessibilityLabel={`system-tab-${tabKey}`} selected={selected()} onPress={() => activeTab.set(tabKey)} class={`h-7 flex-1 flex-row items-center justify-center gap-1 whitespace-nowrap px-3 text-xs font-medium hover:bg-accent/40 ${animated() ? "transition-colors" : ""} ${FOCUS} ${DISABLED} ${round("chip")}`}>
                    <Text class={`whitespace-nowrap text-xs font-medium tabular-nums ${selected() ? "text-foreground" : "text-muted-foreground"}`}>{`${label}${count}`}</Text>
                  </Tab>
                );
              })}
            </Tabs>
          </View>

          <Scroll class="min-h-0 flex-1 overflow-hidden" contentClass={embedded() ? "gap-5 px-6 py-5" : "gap-4 px-4 py-4"} scrollbar={PANEL_SCROLLBAR}>
            {activeTab() === "metrics" ? (
              <View class="gap-4">
                <View class={embedded() ? "grid grid-cols-2 gap-4" : "gap-4"}>
                  <MetricCard
                    icon="Cpu" label={resource("cpu")} accent="chart-1" testId="system-cpu"
                    percent={cpu() == null ? null : cpu()! * 100}
                    value={cpu() == null ? "—" : `${systemFixed(cpu()! * 100)}%`}
                    sub={resource("load", { load: loadText() })}
                  />
                  <MetricCard
                    icon="MemoryStick" label={resource("memory")} accent="chart-2" testId="system-memory"
                    percent={memoryPercent()} value={gb(memoryData()?.used)}
                    sub={memoryData() === null ? "—" : resource("memorySub", {
                      used: gb(memoryData()!.used),
                      total: gb(memoryData()!.total),
                      free: gb(memoryData()!.free),
                    })}
                    parts={memoryParts()}
                  />
                </View>
                {systemProbe()?.gpus?.length ? systemProbe()!.gpus.map((gpu, i) => {
                  const name = gpuName(gpu);
                  if (gpu.unified === true) {
                    const backend = gpuText(gpu.backend);
                    const detail = gpuDetailParts(gpu);
                    return (
                      <View class="shrink-0" accessibilityLabel={`system-gpu-${i}`}>
                        <View class={`min-w-0 gap-2 overflow-hidden border border-border/60 bg-card/70 px-4 py-3 ${round("card")}`}>
                          <View class="flex-row items-center justify-between gap-2">
                            <View class="min-w-0 flex-1 flex-row items-center gap-2">
                              <Glyph name="Gauge" size={14} color="chart-3" />
                              <Text class="shrink-0 text-xs font-medium uppercase tracking-wide text-muted-foreground">{resource("gpu")}</Text>
                              <Text class="min-w-0 truncate text-sm font-semibold text-foreground">{name === "" ? "—" : name}</Text>
                            </View>
                            <View class="flex-row items-center gap-1">
                              {backend === "" ? null : <Badge text={backend} tone="neutral" />}
                              <Badge text={t("resource.unified")} tone="neutral" />
                            </View>
                          </View>
                          {detail.length === 0 ? null : (
                            <Text accessibilityLabel={`system-gpu-${i}-info`} class="text-xs text-muted-foreground">{detail.join(" · ")}</Text>
                          )}
                          <View class="gap-2 border-t border-border/50 pt-2">
                            <Text class="text-xs text-muted-foreground">{resource("memory")}</Text>
                            <View accessibilityLabel={`system-gpu-${i}-memory`}>
                              <GpuMemoryFields gpu={gpu} index={i} />
                            </View>
                          </View>
                        </View>
                      </View>
                    );
                  }
                  const title = name === "" ? resource("gpu") : `${resource("gpu")} · ${name}`;
                  const utilization = isSystemNumber(gpu.utilization) ? gpu.utilization : null;
                  const temperature = isSystemNumber(gpu.temperature) ? gpu.temperature : null;
                  const memory = gpuMemory(gpu);
                  const memoryUsed = memory.used;
                  const memoryTotal = memory.total;
                  const vramPct = memoryUsed !== null && memoryTotal !== null ? (memoryUsed / memoryTotal) * 100 : null;
                  const meta = gpuMetaParts(gpu);
                  const utilText = utilization === null ? "—" : resource("util", { n: utilization });
                  const tempText = temperature === null ? "—" : `${temperature}°C`;
                  const memoryText = memoryUsed === null && memoryTotal === null
                    ? "—"
                    : `${memoryUsed === null ? "—" : gb(memoryUsed)} / ${memoryTotal === null ? "—" : gb(memoryTotal)} ${vramLabel()}`;
                  return (
                    <View class="gap-2" accessibilityLabel={`system-gpu-${i}`}>
                      <View class={embedded() ? "grid grid-cols-2 gap-4" : "gap-4"}>
                        <MetricCard
                          icon="Gauge" label={title} accent="chart-3" testId={`system-gpu-${i}-utilization`}
                          percent={utilization} values={systemSeries()[`system-gpu-${i}-utilization`] ?? (utilization === null ? [] : systemValues([utilization]))}
                          value={utilization === null ? "—" : `${systemFixed(utilization, 0)}%`} sub={`${utilText} · ${tempText}`}
                        />
                        <MetricCard
                          icon="Database" label={`${resource("gpu")} ${vramLabel()}`} accent="chart-4" testId={`system-gpu-${i}-memory`}
                          percent={vramPct} values={systemSeries()[`system-gpu-${i}-memory`] ?? (vramPct === null ? [] : [vramPct])}
                          value={memoryUsed === null ? "—" : gb(memoryUsed)} sub={memoryText}
                        />
                      </View>
                      <GpuMemoryFields gpu={gpu} index={i} />
                      {meta.length === 0 ? null : (
                        <Text accessibilityLabel={`system-gpu-${i}-info`} class="text-xs text-muted-foreground">{meta.join(" · ")}</Text>
                      )}
                    </View>
                  );
                }) : (
                  <View class={`shrink-0 border border-border/60 bg-card/70 p-3.5 ${round("card")}`} accessibilityLabel="system-gpu">
                    <Text class="text-xs font-medium uppercase tracking-wide text-muted-foreground">{resource("gpu")}</Text>
                    <Text class="mt-1 text-xs text-muted-foreground">{noGpuText()}</Text>
                  </View>
                )}
              </View>
            ) : (
              <View class="gap-5">
                {self() ? (
                  <View class={`shrink-0 gap-2 border border-border/60 bg-card/70 p-3.5 ${round("card")}`} accessibilityLabel="system-app">
                    <View class="flex-row items-center justify-between gap-2">
                      <View class="flex-row items-center gap-1.5">
                        <Text class="text-xs font-semibold uppercase tracking-wide text-muted-foreground">{resource("app")}</Text>
                        <InfoHint label={resource("app")} text={resource("appProcesses", { n: self()?.count ?? "—" })} />
                      </View>
                      <View class="flex-row items-center gap-2">
                        <Text class="font-mono text-xs tabular-nums text-muted-foreground">{`${systemFixed(self()?.cpu)}% CPU`}</Text>
                        <Text class="font-mono text-xs tabular-nums text-muted-foreground">{self()?.count == null ? "—" : String(self()?.count)}</Text>
                      </View>
                    </View>
                    <Text class="text-2xl font-semibold tracking-tight tabular-nums text-foreground">{mb(self()?.memoryMb)}</Text>
                    <GroupBar processes={processes().filter((p) => p.origin === "app")} />
                  </View>
                ) : null}

                <View class="shrink-0 gap-2">
                  <Section icon="Activity" text={resource("processes")} />
                  <ProcessTable processes={processes()} />
                </View>

                <View class="shrink-0 gap-2">
                  <Section icon="Boxes" text={resource("plugins")} hint={resource("pluginsHint")} />
                  <View class={`overflow-hidden border border-border/60 bg-card/70 ${round("card")}`} accessibilityLabel="system-resources">
                    {plugins().length === 0 ? (
                      <Text class="px-3.5 py-2.5 text-xs text-muted-foreground">{resource("noPlugins")}</Text>
                    ) : plugins().map((pl, idx) => (
                      <View class={`gap-1.5 px-3.5 py-2.5 ${idx === 0 ? "" : "border-t border-border/50"}`} accessibilityLabel={`system-plugin-${pl.id}`}>
                        <View class="flex-row items-center justify-between gap-2">
                          <View class="min-w-0 flex-1 flex-row items-center gap-2">
                            <View class="size-1.5 shrink-0 rounded-full" style={{ backgroundColor: pl.running ? token("success") : token("muted-foreground") }} />
                            <Text class="min-w-0 truncate text-xs font-medium text-foreground">{pl.name}</Text>
                            {pl.version === "" ? null : <Badge tone="neutral" text={pl.version} />}
                          </View>
                          <Text class="shrink-0 font-mono text-xs tabular-nums text-muted-foreground">
                            {`${pl.running ? resource("pluginRunning") : resource("pluginStopped")} · ${systemFixed(pl.cpu)}% · ${mb(pl.memoryMb)}`}
                          </Text>
                        </View>
                        {pl.services.map((sv) => (
                          <View class="flex-row items-center gap-2 pl-3">
                            <View class="size-1.5 shrink-0 rounded-full" style={{ backgroundColor: sv.running ? token("success") : token("muted-foreground") }} />
                            <Text class="min-w-0 flex-1 truncate text-xs text-muted-foreground">{sv.reason ? `${sv.label} · ${sv.reason}` : sv.label}</Text>
                            <Text class="font-mono text-xs tabular-nums text-muted-foreground">{`${sv.count} · ${systemFixed(sv.cpu)}% · ${sv.memoryMb > 0 ? mb(sv.memoryMb) : "—"}`}</Text>
                          </View>
                        ))}
                      </View>
                    ))}
                  </View>
                </View>

                <View class="shrink-0 gap-2">
                  <Section icon="Container" text={resource("containers")} />
                  <View class={`overflow-hidden border border-border/60 bg-card/70 ${round("card")}`} accessibilityLabel="system-containers">
                    {docker() === undefined ? (
                      <Text class="px-3.5 py-2.5 text-xs text-muted-foreground">{resource("readingDocker")}</Text>
                    ) : docker()?.status !== "ready" ? (
                      <Text class="px-3.5 py-2.5 text-xs text-warning">{docker()?.reason || resource("dockerUnavailable")}</Text>
                    ) : dockerServices().length === 0 ? (
                      <Text class="px-3.5 py-2.5 text-xs text-muted-foreground">{resource("noContainers")}</Text>
                    ) : dockerServices().map(({ plugin, service }, idx) => (
                      <View class={`flex-row items-center justify-between gap-2 px-3.5 py-2.5 ${idx === 0 ? "" : "border-t border-border/50"}`}>
                        <View class="min-w-0 flex-1 flex-row items-center gap-2">
                          <View class="size-1.5 shrink-0 rounded-full" style={{ backgroundColor: service.running ? token("success") : token("muted-foreground") }} />
                          <Text class="min-w-0 flex-1 truncate font-mono text-xs font-medium text-foreground">{service.label}</Text>
                          <Badge tone="neutral" text={plugin} />
                        </View>
                        <Text class="shrink-0 font-mono text-xs tabular-nums text-muted-foreground">
                          {`CPU ${systemFixed(service.cpu)}% · ${service.memoryMb > 0 ? mb(service.memoryMb) : "—"}`}
                        </Text>
                      </View>
                    ))}
                  </View>
                </View>
              </View>
            )}
          </Scroll>
        </View>
      )}
    </View>
  );
}
