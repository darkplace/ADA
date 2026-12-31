export function fmtDate(ms: number): string {
  const d = new Date(ms);
  return Number.isNaN(d.getTime()) ? String(ms) : `${d.toISOString().slice(0, 16).replace("T", " ")} UTC`;
}

/** The clock time of an event, as the legacy log shows it (UTC, as `fmtDate`): `23:05:07`. */
export function fmtClock(ms: number): string {
  const d = new Date(ms);
  return Number.isNaN(d.getTime()) ? String(ms) : d.toISOString().slice(11, 19);
}

export function fmtInt(n: number): string {
  return String(Math.trunc(n)).replace(/\B(?=(\d{3})+(?!\d))/g, ",");
}

/**
 * Compact token units: `950`, `12k`, `1.5M`, `1.2B`, `2T`; M/B/T keep one decimal and drop `.0`.
 * A rounded value that reaches 1000 of its unit promotes to the next unit (`999,500` -> `1M`),
 * while values rounding below it stay in the smaller unit (`999,499` -> `999k`).
 */
export function fmtTokens(n: number): string {
  if (!Number.isFinite(n) || n <= 0) return "0";
  if (n >= 1_000_000_000_000) return `${Number((n / 1_000_000_000_000).toFixed(1))}T`;
  if (n >= 1_000_000_000) {
    const billions = Number((n / 1_000_000_000).toFixed(1));
    return billions >= 1000 ? `${Number((n / 1_000_000_000_000).toFixed(1))}T` : `${billions}B`;
  }
  if (n >= 1_000_000) {
    const millions = Number((n / 1_000_000).toFixed(1));
    return millions >= 1000 ? `${Number((n / 1_000_000_000).toFixed(1))}B` : `${millions}M`;
  }
  if (n >= 1000) {
    const thousands = Math.round(n / 1000);
    return thousands >= 1000 ? `${Number((n / 1_000_000).toFixed(1))}M` : `${thousands}k`;
  }
  return String(n);
}

/** Compact context-window size for the model picker: `200K`, `1M`, `1.5M`. */
export function fmtCompact(n: number): string {
  if (!Number.isFinite(n) || n <= 0) return "";
  if (n >= 1_000_000) return `${Number((n / 1_000_000).toFixed(1))}M`;
  if (n >= 1000) return `${Math.round(n / 1000)}K`;
  return String(Math.round(n));
}

export function fmtBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
}

/** Elapsed time as minutes and seconds: `0:07`, `10:00`. */
export function fmtElapsed(ms: number): string {
  const seconds = Math.max(0, Math.floor(ms / 1000));
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
}

/** The legacy `usd`: `$0.00`, four decimals under a cent, two above. */
export function fmtUsd(usd: number): string {
  if (!usd) return "$0.00";
  return usd < 0.01 ? `$${usd.toFixed(4)}` : `$${usd.toFixed(2)}`;
}

/**
 * A price that is never invented: `costKnown === false` renders the localized unknown-price state
 * instead of `$0.00`, while a known (or legacy unmarked) amount keeps `fmtUsd`.
 */
export function fmtCost(usd: number | undefined, costKnown: boolean | undefined, unknown: string): string {
  if (costKnown === false) return unknown;
  return fmtUsd(usd ?? 0);
}

/**
 * The legacy `when`: "just now", minutes and hours ago, then the date. `tr` is the screen's `t`;
 * `n` is replaced by hand because the dictionary has no interpolation.
 */
export function fmtWhen(ms: number, tr: (key: string) => string, now: number = Date.now()): string {
  const seconds = Math.round((now - ms) / 1000);
  if (Number.isNaN(seconds)) return String(ms);
  if (seconds < 60) return tr("pjJustNow");
  if (seconds < 3600) return tr("pjMinAgo").replace("{n}", String(Math.floor(seconds / 60)));
  if (seconds < 86_400) return tr("pjHoursAgo").replace("{n}", String(Math.floor(seconds / 3600)));
  return new Date(ms).toISOString().slice(0, 10);
}

/** What a line of a unified diff is (legacy `DiffLine`, `format.ts:57`). */
export type DiffLine = { kind: "add" | "del" | "hunk" | "file" | "ctx"; text: string };

/**
 * A unified diff split into its lines, each with what it is (legacy `diffLines`, `format.ts:62-69`):
 * the `+++`/`---` headers, the `@@` hunk starts, an added line, a removed one, and everything else.
 */
export function diffLines(diff: string): DiffLine[] {
  return diff.split("\n").map((text) => {
    if (text.startsWith("+++") || text.startsWith("---")) return { kind: "file", text };
    if (text.startsWith("@@")) return { kind: "hunk", text };
    if (text.startsWith("+")) return { kind: "add", text };
    if (text.startsWith("-")) return { kind: "del", text };
    return { kind: "ctx", text };
  });
}
