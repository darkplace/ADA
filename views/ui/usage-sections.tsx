// The shared sections of the two usage pages (dock panel Usage and Settings › Usage & spend): the
// native tab strip, the account cards, the provider quota gauges, the monthly budget donut and
// the spend share donuts. One implementation, so both screens stay identical.
import { Text, token, View } from "nsh";
import { Tab, Tabs } from "nsh/base";
import { fmtTokens, fmtUsd } from "../format";
import { GLYPH_SIZE, Glyph } from "../glyph";
import { snapshot, t } from "../store";
import {
  type UsageLedgerBucket,
  type UsageProbe,
  usageProbe,
} from "../system-probes";
import {
  DISABLED,
  FOCUS,
  InfoHint,
  fill,
  round,
} from "./kit";
import { type BadgeToneName, Badge } from "./surfaces";
import {
  DonutGauge,
  ShareDonut,
  pct,
  quotaTone,
  quotaUsedRatio,
  toneByRatio,
  type ShareRow,
} from "./usage-charts";
import {
  bucketShareRows,
  budgetTone,
  quotaList,
  quotaPercents,
  quotaWindowLabel,
  quotaWindows,
  resetClock,
  resetText,
  usedAvailableText,
} from "./usage-model";

// ---- Tabs --------------------------------------------------------------------------------------

export type UsageTabId = "accounts" | "spend" | "quotas" | "tasks" | "budgets";

/** The native `Tabs` strip the usage pages share: underline indicator, roles and arrow keys natively. */
export function UsageTabs(props: {
  value: UsageTabId;
  onChange: (id: UsageTabId) => void;
  tabs: { id: UsageTabId; label: string }[];
  accessibilityLabel?: string;
}) {
  return (
    <Tabs
      orientation="horizontal"
      accessibilityLabel={props.accessibilityLabel ?? "usage-tabs"}
      indicatorClass="bottom-0 h-[2px] rounded-full bg-primary"
      class="flex-row flex-nowrap items-center gap-1 border-b border-border/70 pb-1"
    >
      {props.tabs.map((tab) => {
        const on = (): boolean => props.value === tab.id;
        return (
          <Tab
            accessibilityLabel={`usage-tab ${tab.id}`}
            selected={on()}
            onPress={() => props.onChange(tab.id)}
            class={`h-8 min-h-0 shrink-0 flex-row items-center gap-1.5 px-3 text-xs font-medium hover:bg-accent/70 active:bg-accent ${FOCUS} ${DISABLED} ${round("control")} ${on() ? "text-foreground" : "text-muted-foreground"}`}
          >
            <Text class={on() ? "whitespace-nowrap text-xs font-semibold text-foreground" : "whitespace-nowrap text-xs font-medium text-muted-foreground"}>
              {tab.label}
            </Text>
          </Tab>
        );
      })}
    </Tabs>
  );
}

// ---- Accounts ----------------------------------------------------------------------------------

/** One account of `snapshot().usage.accounts`: a gauge when balance and spend exist, else the figures. */
function AccountRow(props: { account: NonNullable<NonNullable<ReturnType<typeof snapshot>["usage"]>["accounts"]>[number]; index: number }) {
  const balance = (): number | undefined => props.account.balanceUsd;
  const cost = (): number | undefined => props.account.costUsd;
  const total = (): number => (balance() ?? 0) + (cost() ?? 0);
  const hasGauge = (): boolean => balance() !== undefined && cost() !== undefined && total() > 0;
  const usedRatio = (): number => (hasGauge() ? (cost() ?? 0) / total() : 0);
  const percents = (): { used: number; left: number } => quotaPercents(1 - usedRatio());
  return (
    <View class="flex-row flex-wrap items-center gap-3 px-3.5 py-3" accessibilityLabel={`usage-account-row-${props.index}`}>
      {hasGauge() ? (
        <DonutGauge
          ratio={usedRatio()}
          tone={toneByRatio(usedRatio())}
          valueText={`${percents().used}%`}
          label={props.account.label ?? props.account.provider}
          caption={usedAvailableText(percents().used, percents().left)}
          size={76}
          accessibilityLabel={`usage-account-gauge ${props.account.id ?? props.account.provider}`}
        />
      ) : null}
      <View class="min-w-[10rem] flex-1 gap-1">
        <View class="flex-row flex-wrap items-center justify-between gap-2">
          <Text class="min-w-0 text-xs font-medium text-foreground">{props.account.label ?? props.account.provider}</Text>
          {props.account.plan ? <Badge text={props.account.plan} /> : null}
        </View>
        {props.account.account ? <Text class="text-xs text-muted-foreground">{props.account.account}</Text> : null}
        <View class="flex-row flex-wrap items-center gap-2 pt-0.5">
          {balance() !== undefined ? (
            <Text class="text-sm font-semibold tabular-nums text-foreground">{`${fmtUsd(balance()!)} ${t("usage.available")}`}</Text>
          ) : null}
          {cost() !== undefined ? <Text class="font-mono text-xs tabular-nums text-muted-foreground">{fmtUsd(cost()!)}</Text> : null}
          {props.account.tokensIn !== undefined || props.account.tokensOut !== undefined ? (
            <Text class="font-mono text-xs tabular-nums text-muted-foreground">{fmtTokens((props.account.tokensIn ?? 0) + (props.account.tokensOut ?? 0))}</Text>
          ) : null}
          {!hasGauge() && balance() === undefined && cost() === undefined && props.account.tokensIn === undefined && props.account.tokensOut === undefined ? (
            <Badge text={t("usage.notExposed")} />
          ) : null}
        </View>
        {props.account.error ? <Text class="text-xs text-destructive">{props.account.error}</Text> : null}
      </View>
    </View>
  );
}

/** The single-account usage probe: used against total in a donut, or the reason it is not exposed. */
function SingleAccount(props: { probe: UsageProbe }) {
  const available = (): boolean => props.probe.available !== false;
  const total = (): number => (props.probe.available === false ? 0 : props.probe.total);
  const used = (): number => (props.probe.available === false ? 0 : props.probe.used);
  const remaining = (): number => (props.probe.available === false ? 0 : props.probe.remaining);
  const ratio = (): number => (total() > 0 ? used() / total() : 0);
  const percents = (): { used: number; left: number } => quotaPercents(total() > 0 ? remaining() / total() : 0);
  return (
    <View class={`border border-border/60 bg-card/70 p-3.5 ${round("card")}`} accessibilityLabel="usage-account">
      <View class="flex-row flex-wrap items-center gap-2">
        <Text class="min-w-0 flex-1 text-xs font-medium text-foreground">{props.probe.provider}</Text>
        {available() ? null : <Badge text={t("usage.notExposed")} />}
      </View>
      {available() ? (
        <View class="flex-row flex-wrap items-center gap-4 pt-2">
          <DonutGauge
            ratio={ratio()}
            tone={toneByRatio(ratio())}
            valueText={total() > 0 ? `${percents().used}%` : "—"}
            label={t("usage.used")}
            caption={total() > 0 ? usedAvailableText(percents().used, percents().left) : undefined}
            size={84}
            accessibilityLabel="usage-account-gauge"
          />
          <View class="min-w-[10rem] flex-1 gap-1">
            <Text class="text-base font-semibold tabular-nums text-foreground">{`${fmtUsd(remaining())} ${t("usage.available")}`}</Text>
            <Text class="font-mono text-xs tabular-nums text-muted-foreground">
              {`${t("usage.used")} ${fmtUsd(used())} ${t("usage.of")} ${fmtUsd(total())}`}
            </Text>
          </View>
        </View>
      ) : (
        <Text class="pt-1.5 text-xs leading-snug text-destructive">
          {props.probe.available === false ? props.probe.error : ""}
        </Text>
      )}
    </View>
  );
}

/** The accounts section: the snapshot's accounts, else the single usage probe, else the honest empty text. */
export function AccountCards() {
  const multi = (): NonNullable<NonNullable<ReturnType<typeof snapshot>["usage"]>["accounts"]> => snapshot().usage?.accounts ?? [];
  const probe = (): UsageProbe | null => usageProbe();
  return (
    <View class="gap-2" accessibilityLabel="usage-accounts">
      {multi().length > 0 ? (
        <View class={`overflow-hidden border border-border/60 bg-card/70 ${round("card")}`} accessibilityLabel="usage-accounts-list">
          {multi().map((account, index) => (
            <View class={index === 0 ? "" : "border-t border-border/50"}>
              <AccountRow account={account} index={index} />
            </View>
          ))}
        </View>
      ) : probe() === null ? (
        <Text class="text-xs text-muted-foreground">{t("usage.noAccounts")}</Text>
      ) : (
        <SingleAccount probe={probe()!} />
      )}
    </View>
  );
}

// ---- Quota windows -----------------------------------------------------------------------------

/** Every published quota window as a native donut gauge with its used share, tone, reset and detail. */
export function QuotaWindowCards(props: { source?: boolean }) {
  const list = (): ReturnType<typeof quotaList> => quotaList();
  return (
    <View class="gap-2" accessibilityLabel="usage-quotas">
      {list().length === 0 ? (
        <Text class="text-xs text-muted-foreground">{t("usage.quotaEmpty")}</Text>
      ) : (
        <View class={`overflow-hidden border border-border/60 bg-card/70 ${round("card")}`} accessibilityLabel="usage-quota-table">
          {list().map((quota, index) => (
            <View class={`gap-2.5 px-3.5 py-3 ${index === 0 ? "" : "border-t border-border/50"}`} accessibilityLabel={`usage-quota ${quota.provider}`}>
              <View class="flex-row items-center gap-2">
                <Text class="min-w-0 flex-1 truncate text-xs font-medium text-foreground">{quota.label}</Text>
                {quota.error === undefined ? (
                  <Text class="shrink-0 font-mono text-xs tabular-nums text-muted-foreground">{new Date(quota.checkedAt).toLocaleTimeString()}</Text>
                ) : (
                  <Badge tone="bad" text={t("usage.quotaUnavailable")} />
                )}
              </View>
              {quota.error !== undefined ? (
                <Text class="text-xs leading-snug text-destructive">{quota.error}</Text>
              ) : quotaWindows(quota).length === 0 ? (
                <Text class="text-xs text-muted-foreground">{t("usage.quotaUnavailable")}</Text>
              ) : (
                <View class="flex-row flex-wrap gap-3">
                  {quotaWindows(quota).map(({ group, window: win }) => {
                    const percents = (): { used: number; left: number } => quotaPercents(win.remaining);
                    const reset = (): string => resetText(win.resetAt);
                    const clock = (): string => resetClock(win.resetAt);
                    const windowName = (): string => quotaWindowLabel(win.window);
                    return (
                      <View
                        focusable
                        class={`min-w-[7.5rem] items-center gap-1 px-2 py-1.5 hover:bg-accent/20 ${FOCUS} ${round("control")}`}
                        accessibilityLabel={`usage-quota-window ${quota.provider} ${win.window}`}
                      >
                        <DonutGauge
                          ratio={quotaUsedRatio(win.remaining)}
                          tone={quotaTone(win.remaining)}
                          valueText={`${percents().used}%`}
                          label={windowName()}
                          caption={usedAvailableText(percents().used, percents().left)}
                          size={88}
                          tooltip={
                            <View class="gap-1">
                              <Text class="text-xs font-semibold text-popover-foreground">{`${quota.label} · ${windowName()}`}</Text>
                              <Text class="text-xs text-muted-foreground">{group}</Text>
                              <Text class="font-mono text-xs tabular-nums text-popover-foreground">{fill(t("usage.usedPct"), { percent: percents().used })}</Text>
                              <Text class="font-mono text-xs tabular-nums text-popover-foreground">{fill(t("usage.leftPct"), { percent: percents().left })}</Text>
                              {reset() === "" ? null : <Text class="font-mono text-xs tabular-nums text-muted-foreground">{reset()}</Text>}
                              {clock() === "" ? null : <Text class="font-mono text-xs tabular-nums text-muted-foreground">{clock()}</Text>}
                            </View>
                          }
                          accessibilityLabel={`usage-quota-gauge ${quota.provider} ${win.window}`}
                        />
                        {reset() === "" ? null : <Text class="font-mono text-xs tabular-nums text-muted-foreground">{reset()}</Text>}
                      </View>
                    );
                  })}
                </View>
              )}
            </View>
          ))}
        </View>
      )}
      {props.source === true ? <Text class="text-xs text-muted-foreground">{t("usage.quotaSource")}</Text> : null}
    </View>
  );
}

// ---- Monthly budget ----------------------------------------------------------------------------

const BUDGET_BADGE: Record<"primary" | "warning" | "destructive", BadgeToneName> = {
  primary: "success",
  warning: "warning",
  destructive: "bad",
};

/** The month's spend against its cap: a native donut gauge, the warning in words and the all-time line. */
export function BudgetDonut(props: {
  total: number;
  cap: number;
  warnPercent: number;
  tasks: number;
  allTime?: number;
  accessibilityLabel?: string;
  gaugeLabel?: string;
  gaugeAccessibilityLabel?: string;
}) {
  const total = (): number => props.total;
  const cap = (): number => props.cap;
  const tone = (): "primary" | "warning" | "destructive" => budgetTone(total(), cap(), props.warnPercent);
  const sharePct = (): number => (cap() > 0 ? pct(total() / cap()) : 0);
  const over = (): boolean => cap() > 0 && total() >= cap();
  return (
    <View class={`gap-2 border border-border/60 bg-card/70 p-4 ${round("card")}`} accessibilityLabel={props.accessibilityLabel ?? "usage-month"}>
      <View class="flex-row flex-wrap items-start justify-between gap-2">
        <View class="min-w-0 gap-1">
          <View class="flex-row items-center gap-1.5">
            <Glyph name="Coins" size={GLYPH_SIZE.badge} tone="neutral" />
            <Text class="text-xs font-semibold uppercase tracking-wide text-muted-foreground">{t("spend.thisMonth")}</Text>
            <InfoHint label={t("spend.thisMonth")} text={t("usage.totalHint")} />
          </View>
          <Text
            class={tone() === "destructive" ? "text-2xl font-semibold tabular-nums text-destructive" : "text-2xl font-semibold tabular-nums text-foreground"}
            style={tone() === "warning" ? { color: token("warning") } : undefined}
          >
            {fmtUsd(total())}
          </Text>
        </View>
        <Badge
          tone={cap() > 0 ? BUDGET_BADGE[tone()] : "neutral"}
          text={cap() > 0 ? fill(t("usage.ofCap"), { cap: fmtUsd(cap()) }) : t("usage.noCap")}
        />
      </View>
      <View class="flex-row flex-wrap items-center gap-4">
        <DonutGauge
          ratio={cap() > 0 ? total() / cap() : 0}
          tone={tone()}
          valueText={cap() > 0 ? `${sharePct()}%` : fmtUsd(total())}
          label={props.gaugeLabel ?? t("usage.monthGauge")}
          caption={cap() > 0 ? fill(t("usage.ofCap"), { cap: fmtUsd(cap()) }) : t("usage.noCap")}
          size={104}
          accessibilityLabel={props.gaugeAccessibilityLabel ?? "usage-month-gauge"}
        />
        <View class="min-w-[8rem] flex-1 gap-1">
          <Text class="text-xs tabular-nums text-muted-foreground">{`${props.tasks} ${t("usage.tasks")}`}</Text>
          {props.allTime !== undefined && props.allTime - total() >= 0.005 ? (
            <Text class="text-xs tabular-nums text-muted-foreground" accessibilityLabel="usage-all-time">
              {fill(t("ux.usageAllTime"), { cost: fmtUsd(props.allTime) })}
            </Text>
          ) : null}
          {tone() !== "primary" ? (
            <View accessibilityLabel="usage-month-warn" class="flex-row items-center gap-1.5">
              <Glyph name="TriangleAlert" size={GLYPH_SIZE.badge} tone={tone() === "destructive" ? "destructive" : "warning"} />
              <Text
                class={tone() === "destructive" ? "text-xs text-destructive" : "text-xs"}
                style={tone() === "warning" ? { color: token("warning") } : undefined}
              >
                {over()
                  ? fill(t("main.budget.monthly"), { spent: fmtUsd(total()), cap: fmtUsd(cap()) })
                  : fill(t("usage.warnAt"), { percent: props.warnPercent })}
              </Text>
            </View>
          ) : null}
        </View>
      </View>
    </View>
  );
}

// ---- Spend shares ------------------------------------------------------------------------------

/** The spend of a bucket list as a share donut (cost per provider or project) with its legend. */
export function BucketShareDonut(props: {
  kind: "provider" | "project";
  buckets: UsageLedgerBucket[];
  rows?: ShareRow[];
  accessibilityLabel?: string;
}) {
  const rows = (): ShareRow[] => props.rows ?? bucketShareRows(props.buckets, props.kind);
  const total = (): number => rows().reduce((sum, row) => sum + (row.value > 0 ? row.value : 0), 0);
  return (
    <ShareDonut
      rows={rows()}
      centerText={fmtUsd(total())}
      centerCaption={t("usage.cost")}
      format={fmtUsd}
      accessibilityLabel={props.accessibilityLabel ?? `usage-share ${props.kind}`}
    />
  );
}
