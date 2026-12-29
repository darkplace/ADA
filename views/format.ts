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

/** The legacy `compactTokens`: `950`, `12k`, `1.5M`. */
export function fmtTokens(n: number): string {
  return n >= 1_000_000 ? `${Number((n / 1_000_000).toFixed(1))}M` : n >= 1000 ? `${Math.round(n / 1000)}k` : String(n);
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
