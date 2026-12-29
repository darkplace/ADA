// Usage: what the recorded tasks cost (summed from the database, nothing estimated), the budgets
// and the shell's own ledger (`ada.usage.probe`): rolling windows, provider quota windows and the
// spend split, all with the same native tabs and donuts as the dock's Usage panel.
import { effect, signal, Text, token, untracked, View } from "nsh";
import { Bar, Grid, Plot, PlotAxis } from "nsh/base/plot";
import { fmtTokens, fmtUsd } from "../../format";
import { settingNum, saveSettings, settings, snapshot, t } from "../../store";
import { refreshUsage, usageProbe, type UsageLedger, type UsageLedgerWindow } from "../../system-probes";
import { MoneyRow, SettingSlider } from "./controls";
import { DataTable, NativeDataTable, type DataTableCell, type DataTableHeaderCell } from "../../ui/data";
import { ActionButton, fill, fmt, round, scopedTrack } from "../../ui/kit";
import { ErrorBanner, SectionCard, Stat, TonePanel } from "../../ui/surfaces";
import { ShareDonut } from "../../ui/usage-charts";
import { providerLabel, tokenShareRows } from "../../ui/usage-model";
import {
  AccountCards,
  BucketShareDonut,
  BudgetDonut,
  QuotaWindowCards,
  UsageTabs,
  type UsageTabId,
} from "../../ui/usage-sections";
import { exportUsageCsv, usageExportBusy, usageExportResult } from "../../wave4";

/** The three rolling windows the ledger publishes, in the legacy order (5 h, 7 days, 30 days). */
const WINDOWS: { key: UsageLedgerWindow["key"]; label: string }[] = [
  { key: "5h", label: "usWindow5h" },
  { key: "week", label: "usWindowWeek" },
  { key: "month", label: "usWindowMonth" },
];

const windowLabel = (key: UsageLedgerWindow["key"]): string => {
  const entry = WINDOWS.find((window) => window.key === key);
  return entry === undefined ? key : t(entry.label);
};

interface Total {
  key: string;
  label: string;
  costUsd: number;
  tasks: number;
}

function group(keyOf: (taskIndex: number) => { key: string; label: string }): Total[] {
  const totals = new Map<string, Total>();
  snapshot().tasks.forEach((task, index) => {
    const { key, label } = keyOf(index);
    const entry = totals.get(key) ?? { key, label, costUsd: 0, tasks: 0 };
    entry.costUsd += task.costUsd;
    entry.tasks += 1;
    totals.set(key, entry);
  });
  return [...totals.values()].sort((a, b) => b.costUsd - a.costUsd);
}

interface TopTaskRow {
  title: string;
  project: string;
  provider: string;
  cost: string;
}

function RollingWindowsChart(props: { windows: UsageLedgerWindow[] }) {
  const hovered = signal<UsageLedgerWindow | null>(null);
  const rows = (): UsageLedgerWindow[] =>
    WINDOWS.map((window) => props.windows.find((entry) => entry.key === window.key)).filter(
      (entry): entry is UsageLedgerWindow => entry !== undefined,
    );
  const maxCost = (): number => Math.max(0.01, ...rows().map((row) => row.costUsd));
  const midCost = (): number => maxCost() / 2;
  return (
    <View class="px-4 pt-3 pb-1" accessibilityLabel="settings-usage-windows-chart">
      <Plot
        data={rows()}
        xScale={{ type: "band", paddingInner: 0.25, paddingOuter: 0.12 }}
        yScale={{ type: "linear", domain: [0, maxCost()] }}
        accessibilityLabel={t("usage.windows")}
        accessibilityValue={{ text: hovered() ? `${windowLabel(hovered()!.key)}: ${fmtUsd(hovered()!.costUsd)}` : fmtUsd(rows()[0]?.costUsd ?? 0) }}
        onHoverChange={({ index }) => hovered.set(index === null ? null : (rows()[index] ?? null))}
        tooltipContent={hovered() ? (
          <View class={`border border-border bg-popover px-2 py-1 shadow-md ${round("control")}`}>
            <Text class="text-xs font-medium text-popover-foreground">{`${windowLabel(hovered()!.key)} · ${fmtUsd(hovered()!.costUsd)}`}</Text>
          </View>
        ) : undefined}
        crossLineClass="w-full bg-accent/25"
        class="mb-6 ml-14 h-36"
      >
        <Grid y={[0, midCost(), maxCost()]} style={{ stroke: token("border") }} />
        <Bar value="costUsd" cornerRadii={{ topLeft: 4, topRight: 4 }} inactiveOpacity={0.55} style={{ fill: token("chart-1") }} />
        <PlotAxis
          placement="left"
          tickValues={[0, midCost(), maxCost()]}
          format={(value) => fmtUsd(value)}
          labelClass="pr-2 font-mono text-xs tabular-nums text-muted-foreground"
        />
        <PlotAxis
          placement="bottom"
          format={(index) => (rows()[index] ? windowLabel(rows()[index]!.key) : "")}
          labelClass="pt-2 text-xs text-muted-foreground"
        />
      </Plot>
    </View>
  );
}

export function Usage() {
  const track = scopedTrack();
  const tab = signal<UsageTabId>("accounts");
  const total = (): number => snapshot().tasks.reduce((sum, task) => sum + task.costUsd, 0);
  const count = (): number => snapshot().tasks.length;
  const cap = (): number => settingNum("budgetMonthlyUsd");
  const warn = (): number => settingNum("budgetWarnPercent");
  /** True once the recorded cost reaches the warning percentage of a cap; the legacy page turned its meter and Remaining amber. */
  const nearCap = (spent: number, limit: number): boolean => limit > 0 && spent / limit >= warn() / 100;
  const providerCap = (id: string): number => Number((settings().budgetProviderUsd as Record<string, number> | undefined)?.[id] ?? 0);
  const byProvider = () => group((i) => {
    const id = snapshot().tasks[i].provider;
    return { key: id, label: providerLabel(id) };
  });
  const byProject = () =>
    group((i) => {
      const id = snapshot().tasks[i].projectId;
      return { key: id, label: snapshot().projects.find((p) => p.id === id)?.name ?? id };
    });
  const top = () => [...snapshot().tasks].sort((a, b) => b.costUsd - a.costUsd).slice(0, 8);
  const providerCaps = () => snapshot().settingsChoices.budgetProviders.filter((id) => id !== "custom");
  /** The shell's ledger, absent until its probe answers: the windows are its, never a sum made here. */
  const ledger = (): UsageLedger | null => usageProbe()?.ledger ?? null;
  const windowOf = (key: UsageLedgerWindow["key"]): UsageLedgerWindow | undefined => ledger()?.windows.find((window) => window.key === key);
  // As the legacy page reads the ledger when it opens; `untracked` keeps the probe's own signals out.
  effect(() => {
    untracked(refreshUsage);
  });
  const exp = () => usageExportResult();
  const tabs = (): { id: UsageTabId; label: string }[] => [
    { id: "accounts", label: t("usage.tabAccounts") },
    { id: "spend", label: t("usage.tabSpend") },
    { id: "quotas", label: t("usage.tabQuotas") },
    { id: "tasks", label: t("usage.tabTasks") },
    { id: "budgets", label: t("usage.tabBudgets") },
  ];
  const providerRows = () =>
    byProvider().map((entry) => ({
      key: entry.key,
      label: entry.label,
      value: entry.costUsd,
      meta: `${entry.tasks} ${t("usage.tasks")}${providerCap(entry.key) > 0 ? ` · ${fill(t("usage.ofCap"), { cap: fmtUsd(providerCap(entry.key)) })}` : ""}`,
    }));
  const projectRows = () =>
    byProject().map((entry) => ({
      key: entry.key,
      label: entry.label,
      value: entry.costUsd,
      meta: `${entry.tasks} ${t("usage.tasks")}`,
    }));
  const monthWindow = (): UsageLedgerWindow | undefined => windowOf("month") ?? ledger()?.windows[ledger()!.windows.length - 1];

  return (
    <View class="min-w-0 w-full gap-4" accessibilityLabel="section-usage">
      <View class="flex-row flex-wrap items-center justify-between gap-2">
        <UsageTabs value={tab()} onChange={(id) => tab.set(id)} tabs={tabs()} accessibilityLabel="settings-usage-tabs" />
        <ActionButton
          small
          icon="Download"
          label={t("spend.export")}
          accessibilityLabel="settings-usage-export-csv"
          disabled={usageExportBusy()}
          onPress={() => exportUsageCsv()}
        />
      </View>
      {exp()?.error ? <ErrorBanner text={exp()!.error!} compact /> : null}
      {exp()?.ok ? (
        <TonePanel tone="info" label="settings-usage-export-ok">
          <Text class="text-xs text-foreground">
            {exp()!.path ? `${t("tvExported")}: ${exp()!.path!}` : t("settings.saved")}
          </Text>
        </TonePanel>
      ) : null}

      {tab() === "accounts" ? (
        <View class="min-w-0 w-full gap-4">
          <SectionCard title={t("usage.accounts")} icon="wallet" info={t("usage.accountsHint")}>
            <View class="p-4">
              <AccountCards />
            </View>
          </SectionCard>
          <SectionCard title={t("usage.quotas")} icon="network" info={t("usage.quotaHint")}>
            <View class="p-4">
              <QuotaWindowCards />
            </View>
          </SectionCard>
        </View>
      ) : tab() === "spend" ? (
        <View class="min-w-0 w-full gap-4">
          <View class="flex-row flex-wrap gap-2">
            <Stat label={t("usage.total")} value={fmtUsd(total())} hint={`${count()} ${t("usage.tasks")}`} />
            <Stat
              label={t("settings.monthlyCap")}
              value={cap() > 0 ? fmtUsd(cap()) : t("usage.noLimit")}
              hint={cap() > 0 ? fmt(t("usage.warnAt"), { percent: warn() }) : undefined}
            />
            <Stat
              label={t("usage.remaining")}
              value={cap() > 0 ? fmtUsd(Math.max(0, cap() - total())) : "—"}
              hint={cap() > 0 ? fmt(t("usage.ofCap"), { cap: fmtUsd(cap()) }) : undefined}
              warn={nearCap(total(), cap())}
            />
            <Stat label={t("usage.avgTask")} value={count() > 0 ? fmtUsd(total() / count()) : "—"} />
          </View>
          <BudgetDonut
            total={total()}
            cap={cap()}
            warnPercent={warn()}
            tasks={count()}
            accessibilityLabel="settings-usage-month"
            gaugeAccessibilityLabel="settings-usage-month-gauge"
          />
          <SectionCard title={t("usage.windows")} icon="history" info={t("usage.windowsHint")}>
            <View class="flex-row flex-wrap gap-2 px-4 py-3" accessibilityLabel="settings-usage-windows">
              {WINDOWS.map((window) => {
                const entry = windowOf(window.key);
                return (
                  <Stat
                    label={t(window.label)}
                    value={entry === undefined ? "—" : fmtUsd(entry.costUsd)}
                    hint={
                      entry === undefined
                        ? t("common.none")
                        : `${entry.tasks} ${t("usage.tasks")} · ${fmtTokens(entry.tokensIn)} ${t("usage.tokensIn")} · ${fmtTokens(entry.tokensOut)} ${t("usage.tokensOut")}`
                    }
                  />
                );
              })}
            </View>
            {ledger() !== null ? <RollingWindowsChart windows={ledger()!.windows} /> : null}
            <View class="gap-2 border-t border-border/60 px-4 py-3" accessibilityLabel="settings-usage-tokens">
              <Text class="text-xs font-semibold uppercase tracking-wide text-muted-foreground">{t("usage.tokensShare")}</Text>
              <ShareDonut
                rows={monthWindow() ? tokenShareRows(monthWindow()!) : []}
                format={fmtTokens}
                centerText={fmtTokens(monthWindow() ? monthWindow()!.tokensIn + monthWindow()!.tokensOut : 0)}
                centerCaption={t("usage.tokensShare")}
                accessibilityLabel="settings-usage-tokens-share"
                size={104}
              />
            </View>
          </SectionCard>
          <SectionCard title={t("usage.byProvider")} icon="network" info={t("usage.byProviderHint")}>
            <View class="p-4" accessibilityLabel="settings-usage-provider-chart">
              <BucketShareDonut kind="provider" buckets={[]} rows={providerRows()} accessibilityLabel="settings-usage-provider-share" />
            </View>
          </SectionCard>
          <SectionCard title={t("usage.byProject")} icon="folder" info={t("usage.byProjectHint")}>
            <View class="p-4">
              <BucketShareDonut kind="project" buckets={[]} rows={projectRows()} accessibilityLabel="settings-usage-project-share" />
            </View>
          </SectionCard>
        </View>
      ) : tab() === "quotas" ? (
        <View class="min-w-0 w-full gap-4">
          <SectionCard title={t("usage.quotas")} icon="network" info={t("usage.quotaHint")}>
            <View class="p-4">
              <QuotaWindowCards source />
            </View>
          </SectionCard>
        </View>
      ) : tab() === "tasks" ? (
        <View class="min-w-0 w-full gap-4">
          <SectionCard title={t("usage.topTasks")} icon="wallet">
            {top().length === 0 ? (
              <Text class="px-4 pb-3 text-xs text-muted-foreground">{t("builder.noActivity")}</Text>
            ) : (
              <NativeDataTable<TopTaskRow>
                accessibilityLabel="settings-usage-top-tasks"
                columns={[
                  { key: "title", title: t("usage.task"), grow: 1, minWidth: 160 },
                  { key: "project", title: t("usage.project"), width: 140 },
                  { key: "provider", title: t("usage.provider"), width: 112 },
                  { key: "cost", title: t("usage.cost"), width: 96, align: "end" },
                ]}
                data={top().map((task) => ({
                  title: task.title,
                  project: snapshot().projects.find((p) => p.id === task.projectId)?.name ?? "—",
                  provider: task.provider || "—",
                  cost: fmtUsd(task.costUsd),
                }))}
                rowHeight={34}
                headerHeight={32}
                rowHeader={false}
                rowSelectable={false}
                columnSelectable={false}
                resizableColumns={false}
                movableColumns={false}
                stripe
                horizontalScrollbar
                style={{ height: Math.min(Math.max(top().length, 1), 8) * 34 + 34 }}
                classes={{
                  root: "w-full min-w-0 overflow-hidden bg-transparent",
                  header: "border-b border-border/70 bg-muted/30",
                  headerCell: "px-3",
                  row: "border-b border-border/50 hover:bg-accent/40",
                  rowOdd: "bg-muted/15",
                  cell: "px-3 justify-center",
                }}
                renderHeaderCell={(cell: DataTableHeaderCell) => (
                  <View ref={track(`settings-usage:header:${cell.key}`)} class={`w-full flex-row items-center ${cell.key === "cost" ? "justify-end" : "justify-start"}`}>
                    <Text ref={track(`settings-usage:header-text:${cell.key}`)} class="whitespace-nowrap text-xs font-medium uppercase tracking-wide text-muted-foreground">{cell.title}</Text>
                  </View>
                )}
                renderCell={(cell: DataTableCell) => {
                  const isCost = cell.key === "cost";
                  const isMeta = cell.key === "project" || cell.key === "provider";
                  return (
                    <Text class={`line-clamp-1 w-full ${isCost ? "text-end font-mono text-xs tabular-nums text-foreground" : isMeta ? "text-xs text-muted-foreground" : "text-sm text-foreground"}`}>
                      {cell.text}
                    </Text>
                  );
                }}
              />
            )}
          </SectionCard>
          <SectionCard title={t("usage.byProvider")} icon="network">
            {byProvider().length === 0 ? (
              <Text class="px-4 pb-3 text-xs text-muted-foreground">{t("builder.noActivity")}</Text>
            ) : (
              <DataTable
                label="settings-usage-by-provider-table"
                columns={[{ label: t("usage.provider") }, { label: t("usage.tasks"), class: "text-end" }, { label: t("usage.cost"), class: "text-end" }]}
                rows={byProvider().map((entry) => [
                  <Text class="text-xs text-foreground">{entry.label}</Text>,
                  <Text class="text-end font-mono text-xs tabular-nums text-muted-foreground">{`${entry.tasks} ${t("usage.tasks")}`}</Text>,
                  <Text class="text-end font-mono text-xs tabular-nums text-foreground">{fmtUsd(entry.costUsd)}</Text>,
                ])}
              />
            )}
          </SectionCard>
          <SectionCard title={t("usage.byProject")} icon="folder">
            {byProject().length === 0 ? (
              <Text class="px-4 pb-3 text-xs text-muted-foreground">{t("builder.noActivity")}</Text>
            ) : (
              <DataTable
                label="settings-usage-by-project-table"
                columns={[{ label: t("usage.project") }, { label: t("usage.tasks"), class: "text-end" }, { label: t("usage.cost"), class: "text-end" }]}
                rows={byProject().map((entry) => [
                  <Text class="text-xs text-foreground">{entry.label}</Text>,
                  <Text class="text-end font-mono text-xs tabular-nums text-muted-foreground">{`${entry.tasks} ${t("usage.tasks")}`}</Text>,
                  <Text class="text-end font-mono text-xs tabular-nums text-foreground">{fmtUsd(entry.costUsd)}</Text>,
                ])}
              />
            )}
          </SectionCard>
        </View>
      ) : (
        <View class="min-w-0 w-full gap-4">
          <SectionCard title={t("settings.budgets")} icon="wallet">
            <MoneyRow label={t("settings.monthlyCap")} help={t("settings.monthlyCapHint")} value={cap()} onSave={(value) => saveSettings({ budgetMonthlyUsd: value })} />
            <MoneyRow label={t("settings.taskCap")} help={t("settings.taskCapHint")} value={settingNum("budgetTaskUsd")} onSave={(value) => saveSettings({ budgetTaskUsd: value })} />
            <SettingSlider
              field="budgetWarnPercent"
              label={t("settings.warnAt")}
              help={t("settings.help.warnAt")}
              min={10}
              max={100}
              step={5}
              formatValue={(v) => `${v}%`}
            />
          </SectionCard>
          <SectionCard title={t("settings.providerCaps")} icon="network">
            <Text class="px-4 pb-3 text-xs text-muted-foreground">{t("settings.help.providerCaps")}</Text>
            {providerCaps().map((id) => (
              <MoneyRow
                label={snapshot().providers.find((p) => p.id === id)?.label ?? id}
                value={Number((settings().budgetProviderUsd as Record<string, number> | undefined)?.[id] ?? 0)}
                onSave={(value) =>
                  saveSettings({ budgetProviderUsd: { ...(settings().budgetProviderUsd as Record<string, number>), [id]: value } })
                }
              />
            ))}
          </SectionCard>
        </View>
      )}
    </View>
  );
}
