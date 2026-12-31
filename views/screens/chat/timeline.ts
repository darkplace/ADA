import type { Row } from "../../chat";

/**
 * What the transcript draws, in the order of the conversation: a row of its own, or a run
 * of tool calls folded into one entry. Grouping never reorders and never drops a row.
 */
export type TimelineItem =
  | { kind: "row"; id: string; row: Row }
  | { kind: "tools"; id: string; rows: Row[] };

/** Consecutive tool calls fold from this many on; a lone call keeps its own card. */
export const TOOL_RUN_MIN = 2;

export function isDelegationTool(name: string | undefined): boolean {
  return name === "delegate" || name === "delegate_to_specialist";
}

/** Jev consultations are advisory cards of their own, never folded into a tool run. */
export function isJevTool(name: string | undefined): boolean {
  return name === "jev_route" || name === "jev_review";
}

const timelineCache = new WeakMap<readonly Row[], { shown?: TimelineItem[]; hidden?: TimelineItem[] }>();

export function groupTimeline(rows: readonly Row[], options?: { showReasoning?: boolean }): TimelineItem[] {
  const showReasoning = options?.showReasoning !== false;
  const cached = timelineCache.get(rows);
  if (cached !== undefined) {
    const hit = showReasoning ? cached.shown : cached.hidden;
    if (hit !== undefined) return hit;
  }
  const items: TimelineItem[] = [];
  let run: Row[] = [];
  const flush = (): void => {
    const first = run[0];
    if (first !== undefined && run.length >= TOOL_RUN_MIN) items.push({ kind: "tools", id: `tools:${first.id}`, rows: run });
    else for (const row of run) items.push({ kind: "row", id: row.id, row });
    run = [];
  };
  for (const row of rows) {
    if (!showReasoning && row.role === "thinking") continue;
    if (row.tool !== undefined && !isDelegationTool(row.tool.name) && !isJevTool(row.tool.name)) {
      run.push(row);
      continue;
    }
    flush();
    items.push({ kind: "row", id: row.id, row });
  }
  flush();
  const slot = cached ?? {};
  if (showReasoning) slot.shown = items;
  else slot.hidden = items;
  timelineCache.set(rows, slot);
  return items;
}

/** A run is running while any of its calls is. */
export function runIsLive(rows: readonly Row[]): boolean {
  return rows.some((row) => row.tool?.status === "started");
}

/** A run of the turn in flight (any live card, or a call not stored yet) stays open: it is what the person is watching. */
export function runIsCurrent(rows: readonly Row[]): boolean {
  return rows.some((row) => row.draft || row.tool?.status === "started");
}

/** The last call of a run that has a name: what the folded header says it ended on. */
export function lastToolName(rows: readonly Row[]): string {
  for (let at = rows.length - 1; at >= 0; at -= 1) {
    const name = rows[at]?.tool?.name ?? "";
    if (name !== "") return name;
  }
  return "";
}
