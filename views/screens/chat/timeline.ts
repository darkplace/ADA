import type { Row } from "../../chat";

/**
 * What the transcript draws, in production order: a row of its own, a run of tool calls folded
 * into one entry, or a turn's activity group (reasoning, tool calls and working text) above its
 * final answer. Grouping never reorders and never drops a row.
 */
export type RowTimelineItem =
  | { kind: "row"; id: string; row: Row; finalAnswer?: boolean; divider?: boolean }
  | { kind: "tools"; id: string; rows: Row[] };

export type TimelineItem =
  | RowTimelineItem
  | {
      kind: "activity";
      id: string;
      rows: Row[];
      /** Earlier live ids of any row in the group, so a collapse choice survives stream → stored. */
      aliases: string[];
      running: boolean;
      preview: string;
    };

export type ActivityItem = Extract<TimelineItem, { kind: "activity" }>;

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
const activityRowsCache = new WeakMap<readonly Row[], RowTimelineItem[]>();

/** First non-blank line of a body, trimmed and shortened for a collapsed header preview. */
function linePreview(raw: string): string {
  let start = 0;
  while (start < raw.length && /\s/.test(raw.charAt(start))) start += 1;
  let end = start;
  while (end < raw.length && raw.charAt(end) !== "\n" && raw.charAt(end) !== "\r") end += 1;
  const limit = 160;
  const clipped = end - start > limit;
  const line = raw.slice(start, clipped ? start + limit : end).trimEnd();
  return clipped ? `${line}…` : line;
}

/** What a collapsed turn group says on its header: its last activity, in one bounded line. */
export function activityPreview(rows: readonly Row[]): string {
  const last = rows[rows.length - 1];
  if (last === undefined) return "";
  if (last.role === "thinking") return linePreview(last.body);
  if (last.tool !== undefined) {
    const name = last.tool.name !== "" ? last.tool.name : linePreview(last.tool.summary);
    const tools = rows.filter((row) => row.tool !== undefined).length;
    if (name === "") return "";
    return tools > 1 ? `${tools} · ${name}` : name;
  }
  return linePreview(last.body);
}

function activityAliases(rows: readonly Row[]): string[] {
  const aliases: string[] = [];
  for (const row of rows) {
    for (const id of [row.id, ...(row.aliasIds ?? [])]) {
      if (!aliases.includes(id)) aliases.push(id);
    }
  }
  return aliases;
}

function makeActivity(rows: Row[]): ActivityItem {
  const first = rows[0]!;
  return {
    kind: "activity",
    id: `activity:${first.id}`,
    rows,
    aliases: activityAliases(rows),
    running: rows.some((row) => row.draft || row.tool?.status === "started"),
    preview: activityPreview(rows),
  };
}

/** Consecutive tool calls fold into one line; every other row keeps its place. */
export function foldActivityRows(rows: readonly Row[]): RowTimelineItem[] {
  const cached = activityRowsCache.get(rows);
  if (cached !== undefined) return cached;
  const items: RowTimelineItem[] = [];
  let run: Row[] = [];
  const flush = (): void => {
    const first = run[0];
    if (first !== undefined && run.length >= TOOL_RUN_MIN) items.push({ kind: "tools", id: `tools:${first.id}`, rows: run });
    else for (const row of run) items.push({ kind: "row", id: row.id, row });
    run = [];
  };
  for (const row of rows) {
    if (row.tool !== undefined && !isDelegationTool(row.tool.name) && !isJevTool(row.tool.name)) {
      run.push(row);
      continue;
    }
    flush();
    items.push({ kind: "row", id: row.id, row });
  }
  flush();
  activityRowsCache.set(rows, items);
  return items;
}

function isFinalAnswerRow(row: Row): boolean {
  return row.role === "assistant" && row.tool === undefined && row.body.trim() !== "";
}

export function groupTimeline(rows: readonly Row[], options?: { showReasoning?: boolean }): TimelineItem[] {
  const showReasoning = options?.showReasoning !== false;
  const cached = timelineCache.get(rows);
  if (cached !== undefined) {
    const hit = showReasoning ? cached.shown : cached.hidden;
    if (hit !== undefined) return hit;
  }
  const items: TimelineItem[] = [];
  let turn: Row[] | null = null;
  let orphans: Row[] = [];

  const flushOrphans = (): void => {
    if (orphans.length === 0) return;
    for (const item of foldActivityRows(orphans)) items.push(item);
    orphans = [];
  };

  const flushTurn = (): void => {
    if (turn === null) return;
    const turnRows = turn;
    turn = null;
    if (turnRows.length === 0) return;
    const last = turnRows[turnRows.length - 1]!;
    if (isFinalAnswerRow(last)) {
      const activityRows = turnRows.slice(0, -1);
      if (activityRows.length > 0) items.push(makeActivity(activityRows));
      items.push({
        kind: "row",
        id: last.id,
        row: last,
        finalAnswer: true,
        ...(activityRows.length > 0 ? { divider: true } : {}),
      });
      return;
    }
    items.push(makeActivity(turnRows));
  };

  for (const row of rows) {
    if (!showReasoning && row.role === "thinking") continue;
    if (row.role === "user") {
      flushOrphans();
      flushTurn();
      items.push({ kind: "row", id: row.id, row });
      turn = [];
      continue;
    }
    if (turn !== null) turn.push(row);
    else orphans.push(row);
  }
  flushOrphans();
  flushTurn();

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
