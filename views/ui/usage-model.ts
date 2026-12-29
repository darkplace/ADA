// The usage data both pages read — the dock panel and Settings › Usage & spend: the provider quota
// windows, their labels and reset text, the share rows of the spend ledger and the budget tone.
// Kept in one place so the two screens never diverge.
import { snapshot, t } from "../store";
import {
  quotaProbe,
  type ProviderQuota,
  type ProviderQuotaWindow,
  type UsageLedgerBucket,
  type UsageLedgerWindow,
} from "../system-probes";
import { fill } from "./kit";
import { pct, quotaUsedRatio, type DonutTone, type ShareRow } from "./usage-charts";

/** The i18n key of each window the providers publish; an unknown window keeps its own label. */
export const QUOTA_WINDOW_LABEL: Record<string, string> = {
  "5h": "usage.quota5h",
  week: "usage.quotaWeekly",
  weekly: "usage.quotaWeekly",
  month: "usage.quotaMonthly",
  monthly: "usage.quotaMonthly",
  auto: "usage.quotaAuto",
  api: "usage.quotaApi",
  plan: "usage.quotaPlan",
  "on-demand": "usage.quotaOnDemand",
};

/** The label of one published quota window. */
export function quotaWindowLabel(window: string): string {
  const key = QUOTA_WINDOW_LABEL[window];
  return key === undefined ? window : t(key);
}

/** The provider quota list: the probe's when it answered with entries, else the snapshot's. */
export function quotaList(): ProviderQuota[] {
  const probed = quotaProbe();
  if (probed !== null && probed.length > 0) return probed;
  const fromSnapshot = snapshot().usage?.quotas;
  return Array.isArray(fromSnapshot) ? (fromSnapshot as ProviderQuota[]) : [];
}

/** One published window and the model family it belongs to. */
export interface QuotaWindowEntry {
  group: string;
  window: ProviderQuotaWindow;
}

/** Every window a provider published, flattened across its model families. */
export function quotaWindows(quota: ProviderQuota): QuotaWindowEntry[] {
  const groups = Array.isArray(quota.groups) ? quota.groups : [];
  return groups.flatMap((group) => (Array.isArray(group.windows) ? group.windows : []).map((window) => ({ group: group.name, window })));
}

/** The display name of a provider: the snapshot catalog's label when it has one, else the id itself. */
export function providerLabel(id: string): string {
  if (!id) return "—";
  return snapshot().providers.find((provider) => provider.id === id)?.label ?? id;
}

/** The label of a provider spend bucket: the catalog's label for its key, else the bucket's own label. */
export function providerShareLabel(bucket: UsageLedgerBucket): string {
  const known = snapshot().providers.find((provider) => provider.id === bucket.key);
  return known?.label ?? (bucket.label || bucket.key || "—");
}

/** How long until a quota window resets, in words ("Resets in 3h"), or empty when unknown. */
export function resetText(iso?: string, now: number = Date.now()): string {
  if (!iso) return "";
  const ms = new Date(iso).getTime() - now;
  if (!Number.isFinite(ms)) return "";
  if (ms <= 0) return t("usage.resetsNow");
  const hours = Math.floor(ms / 3_600_000);
  const days = Math.floor(hours / 24);
  const time =
    days > 0
      ? `${days}d ${hours % 24}h`
      : hours > 0
        ? `${hours}h ${Math.floor((ms % 3_600_000) / 60_000)}m`
        : `${Math.max(1, Math.floor(ms / 60_000))}m`;
  return fill(t("usage.resetsIn"), { time });
}

/** The clock time a quota window resets at, or empty when unknown. */
export function resetClock(iso?: string): string {
  if (!iso) return "";
  const date = new Date(iso);
  return Number.isNaN(date.getTime()) ? "" : date.toLocaleString();
}

/** The used and available percentages of a quota window, rounded for display. */
export function quotaPercents(remaining: number): { used: number; left: number } {
  const used = pct(quotaUsedRatio(remaining));
  const left = Math.max(0, Math.min(100, Math.round((Number.isFinite(remaining) ? remaining : 0) * 100)));
  return { used, left };
}

/** The caption under a quota or balance gauge: "30% used · 70% available". */
export function usedAvailableText(used: number, left: number): string {
  return fill(t("usage.usedAvailable"), { used, left });
}

/** The tone of a spend against its cap: destructive at the cap, warning from the warning share, primary below. */
export function budgetTone(total: number, cap: number, warnPercent: number): "primary" | "warning" | "destructive" {
  if (!(cap > 0)) return "primary";
  if (total >= cap) return "destructive";
  return total / cap >= warnPercent / 100 ? "warning" : "primary";
}

/** A bucket list of the ledger as the rows of a share donut (cost in USD, tasks in the meta line). */
export function bucketShareRows(buckets: UsageLedgerBucket[], kind: "provider" | "project" = "provider"): ShareRow[] {
  return buckets.map((bucket) => ({
    key: bucket.key || bucket.label,
    label: kind === "provider" ? providerShareLabel(bucket) : bucket.label || bucket.key || "—",
    value: Number.isFinite(bucket.costUsd) ? bucket.costUsd : 0,
    meta: `${bucket.tasks} ${t("usage.tasks")}`,
  }));
}

/** The token split of a ledger window as the rows of a share donut (in against out). */
export function tokenShareRows(window: UsageLedgerWindow): ShareRow[] {
  return [
    { key: "in", label: t("usage.tokensIn"), value: Number.isFinite(window.tokensIn) ? window.tokensIn : 0, color: "chart-1" },
    { key: "out", label: t("usage.tokensOut"), value: Number.isFinite(window.tokensOut) ? window.tokensOut : 0, color: "chart-2" },
  ];
}

/** The tone a token gauge would take; here only the type is exported so callers keep one vocabulary. */
export type GaugeTone = DonutTone;
