import { Scroll, Text, View, signal } from "nsh";
import {
  Accordion,
  AccordionHeader,
  AccordionItem,
  AccordionPanel,
  AccordionTrigger,
  Button,
  Collapsible,
  DataTable,
  DiffView,
  Input,
  Tab,
  Tabs,
  TextView,
  Toggle,
  ToggleGroup,
  Tree,
  type DataTableCell,
  type DataTableHeaderCell,
  type DataTableSort,
  type TreeEntry,
  type TreeItem,
} from "nsh/base";
import { currentProject, currentTask, eventsFor } from "../../chat";
import { fmtClock, fmtDate, fmtTokens, fmtUsd } from "../../format";
import { GLYPH_SIZE, Glyph, GlyphTile } from "../../glyph";
import type { IconName } from "../../icons";
import { onPanelLeave } from "../../panels";
import { animated, selectedTaskId, settings, t } from "../../store";
import type { TaskEventRow } from "../../types";
import { DISABLED, FOCUS, HintBox, Section, Tip, clip, fill, round, scopedTrack } from "../../ui/kit";
import { Badge, CollapsibleSection, EmptyState, ErrorBanner, insetCard } from "../../ui/surfaces";
import { NoContext, PANEL_SCROLLBAR, payloadOf } from "./parts";

const STATUS_FILTERS = ["all", "running", "report", "error", "refused", "unverified", "contract"] as const;
type StatusFilter = (typeof STATUS_FILTERS)[number];
type CardTab = "timeline" | "output" | "diff";

const query = signal("");
const statusFilter = signal<StatusFilter>("all");
const toggled = signal<Record<string, boolean>>({});
const runs = signal<Record<string, boolean>>({});
const cardTabs = signal<Record<string, CardTab>>({});
const openToolArgs = signal<Record<string, string[]>>({});
const tableSort = signal<DataTableSort | null>(null);
const selectedDelegationId = signal<number | null>(null);

onPanelLeave("task-delegations", () => {
  query.set("");
  statusFilter.set("all");
  toggled.set({});
  runs.set({});
  cardTabs.set({});
  openToolArgs.set({});
  tableSort.set(null);
  selectedDelegationId.set(null);
});

export const isDelegation = (kind: string): boolean => kind.startsWith("specialist.") || kind === "contract.failed";
export const isAppliedPatch = (kind: string): boolean => kind === "patch.applied";

type Payload = Record<string, unknown>;
type DelegationState = "running" | "report" | "error" | "refused";

interface ContextExcerpt {
  path: string;
  startLine: number;
  endLine: number;
  note: string;
}

interface EvidenceRow {
  kind: string;
  path: string;
  startLine: number;
  endLine: number;
  ref: string;
  claim: string;
  checked: boolean;
  reason: string;
}

interface RepairRow {
  attempt: number;
  errors: string[];
}

interface ContractFailure {
  error: string;
  problems: string[];
  checked: boolean;
  reason: string;
}

interface FileRow {
  path: string;
  op: string;
}

const BODY_MAX = 2_000;
const TITLE_MAX = 120;

const asText = (value: unknown): string =>
  typeof value === "string"
    ? value
    : value === undefined || value === null
      ? ""
      : typeof value === "object"
        ? JSON.stringify(value)
        : String(value);
const asNumber = (value: unknown): number => {
  const number = typeof value === "number" ? value : Number.parseInt(asText(value), 10);
  return Number.isFinite(number) ? number : 0;
};
const asFloat = (value: unknown): number => {
  const number = typeof value === "number" ? value : Number.parseFloat(asText(value));
  return Number.isFinite(number) ? number : 0;
};
const objectOf = (value: unknown): Payload | null =>
  value !== null && value !== undefined && typeof value === "object" && !Array.isArray(value)
    ? (value as Payload)
    : null;
const textList = (value: unknown): string[] =>
  Array.isArray(value) ? value.map((entry) => asText(entry).trim()).filter((entry) => entry !== "") : [];
const firstText = (payload: Payload, ...keys: string[]): string =>
  keys.map((key) => asText(payload[key])).find((text) => text.trim() !== "") ?? "";
const firstLine = (text: string): string =>
  text
    .split(/\r?\n/)
    .map((line) => line.trim())
    .find((line) => line !== "") ?? "";
const short = (text: string, max = TITLE_MAX): string => clip(text, max);
const targetOf = (payload: Payload | null): Payload | null => objectOf(payload?.target);
const contextOf = (payload: Payload | null): Payload | null => objectOf(payload?.context);
const contextObjectiveOf = (context: Payload | null): string => asText(context?.objective).trim();
const contextFilesOf = (context: Payload | null): string[] => textList(context?.files);
const reportFormatOf = (context: Payload | null): string => asText(context?.reportFormat).trim();

const excerptsOf = (context: Payload | null): ContextExcerpt[] => {
  const rows = context?.excerpts;
  if (!Array.isArray(rows)) return [];
  return rows.flatMap((row) => {
    const excerpt = objectOf(row);
    const path = asText(excerpt?.path).trim();
    if (excerpt === null || path === "") return [];
    return [
      {
        path,
        startLine: asNumber(excerpt.startLine),
        endLine: asNumber(excerpt.endLine),
        note: asText(excerpt.note).trim(),
      },
    ];
  });
};

const evidenceOf = (payload: Payload | null): EvidenceRow[] => {
  const rows = payload?.evidence;
  if (!Array.isArray(rows)) return [];
  return rows.flatMap((row) => {
    const evidence = objectOf(row);
    if (evidence === null) return [];
    const claim = asText(evidence.claim).trim();
    if (claim === "") return [];
    return [
      {
        kind: asText(evidence.kind).trim(),
        path: asText(evidence.path).trim(),
        startLine: asNumber(evidence.startLine),
        endLine: asNumber(evidence.endLine),
        ref: asText(evidence.ref).trim(),
        claim,
        checked: evidence.checked === true,
        reason: asText(evidence.reason).trim(),
      },
    ];
  });
};

const splitLines = (text: string): string[] =>
  text
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line !== "");

const repairOf = (payload: Payload | null): RepairRow | null => {
  if (payload === null) return null;
  const errors = textList(payload.errors);
  const fallback = splitLines(asText(payload.error));
  return {
    attempt: asNumber(payload.attempt),
    errors: errors.length > 0 ? errors : fallback,
  };
};

const contractFailureOf = (payload: Payload | null): ContractFailure | null => {
  if (payload === null) return null;
  return {
    error: asText(payload.error).trim(),
    problems: textList(payload.problems),
    checked: payload.checked === true,
    reason: asText(payload.reason).trim(),
  };
};

const contractFailureLines = (failure: ContractFailure): string[] => {
  if (failure.problems.length > 0) return failure.problems;
  const lines = splitLines(failure.error);
  if (lines.length > 0) return lines;
  return splitLines(failure.reason);
};

const runFilesOf = (payload: Payload | null): FileRow[] => {
  const rows = payload?.files;
  if (!Array.isArray(rows)) return [];
  return rows.flatMap((row) => {
    const file = objectOf(row);
    const path = asText(file?.path).trim();
    if (file === null || path === "") return [];
    return [{ path, op: asText(file.op).trim() }];
  });
};

export interface Delegation {
  id: number;
  callId: string;
  at: number;
  lastAt: number;
  request: TaskEventRow | null;
  target: Payload | null;
  context: Payload | null;
  brief: string;
  objective: string;
  title: string;
  events: TaskEventRow[];
  report: string;
  reportChecked: boolean | null;
  reportReason: string;
  validationErrors: string[];
  repairs: RepairRow[];
  contractFailures: ContractFailure[];
  evidence: EvidenceRow[];
  reportFiles: FileRow[];
  copiedIn: string[];
  produced: string[];
  patchId: string;
  applied: string[];
  tokensIn: number;
  tokensOut: number;
  costUsd: number;
  refused: boolean;
  error: string;
  state: DelegationState | null;
}

export function delegationsOf(rows: TaskEventRow[]): Delegation[] {
  const groups: Delegation[] = [];
  let current: Delegation | null = null;
  const opened = (row: TaskEventRow): Delegation => {
    const group: Delegation = {
      id: row.id,
      callId: "",
      at: row.at,
      lastAt: row.at,
      request: null,
      target: null,
      context: null,
      brief: "",
      objective: "",
      title: "",
      events: [],
      report: "",
      reportChecked: null,
      reportReason: "",
      validationErrors: [],
      repairs: [],
      contractFailures: [],
      evidence: [],
      reportFiles: [],
      copiedIn: [],
      produced: [],
      patchId: "",
      applied: [],
      tokensIn: 0,
      tokensOut: 0,
      costUsd: 0,
      refused: false,
      error: "",
      state: null,
    };
    groups.push(group);
    return group;
  };
  for (const row of rows) {
    if (row.kind === "specialist.request") {
      current = opened(row);
      const payload = payloadOf(row);
      current.request = row;
      current.callId = asText(payload?.callId).trim();
      current.target = targetOf(payload);
      current.context = contextOf(payload);
      current.brief = asText(current.context?.brief).trim() || (payload === null ? "" : asText(payload.brief));
      current.objective = asText(current.context?.objective).trim();
      continue;
    }
    if (!isDelegation(row.kind) && row.kind !== "safeguard.refusal") continue;
    if (current === null) current = opened(row);
    const group = current;
    group.lastAt = Math.max(group.lastAt, row.at);
    const payload = payloadOf(row);
    if (group.callId === "" && payload !== null) group.callId = asText(payload.callId).trim();
    if (payload !== null) {
      const inTok = asNumber(payload.tokensIn);
      const outTok = asNumber(payload.tokensOut);
      const cost = asFloat(payload.costUsd);
      if (inTok > 0) group.tokensIn += inTok;
      if (outTok > 0) group.tokensOut += outTok;
      if (cost > 0) group.costUsd += cost;
      if (payload.refused === true) group.refused = true;
    }
    if (row.kind === "safeguard.refusal") {
      group.refused = true;
      group.error = payload === null ? row.summary : asText(payload.error).trim() || row.summary;
      group.state = "refused";
      current = null;
    } else if (row.kind === "specialist.report") {
      group.report = payload === null ? "" : asText(payload.report);
      group.reportChecked =
        payload !== null && typeof payload.checked === "boolean" ? payload.checked : null;
      group.reportReason = payload === null ? "" : asText(payload.reason).trim();
      group.validationErrors = payload === null ? [] : textList(payload.validationErrors);
      group.target = group.target ?? targetOf(payload);
      group.evidence = evidenceOf(payload);
      group.reportFiles = runFilesOf(payload);
      group.copiedIn = payload === null ? [] : textList(payload.copiedIn);
      group.produced = textList(payload?.produced);
      group.patchId = payload === null ? "" : asText(payload.patchId).trim();
      group.objective = group.objective || (payload === null ? "" : asText(payload.objective).trim());
      group.state = "report";
      current = null;
    } else if (row.kind === "specialist.error") {
      group.error = payload === null ? "" : asText(payload.error);
      group.produced = textList(payload?.produced);
      group.target = group.target ?? targetOf(payload);
      group.objective = group.objective || (payload === null ? "" : asText(payload.objective).trim());
      group.state = group.refused ? "refused" : "error";
      current = null;
    } else if (row.kind === "specialist.repair") {
      const repair = repairOf(payload);
      if (repair !== null) group.repairs.push(repair);
    } else if (row.kind === "contract.failed") {
      const failure = contractFailureOf(payload);
      if (failure !== null) group.contractFailures.push(failure);
    } else {
      group.events.push(row);
    }
  }
  const byPatch = new Map<string, Delegation>();
  for (const group of groups) if (group.patchId !== "") byPatch.set(group.patchId, group);
  for (const row of rows) {
    if (!isAppliedPatch(row.kind)) continue;
    const payload = payloadOf(row);
    const group = byPatch.get(asText(payload?.patchId).trim());
    if (group === undefined) continue;
    for (const file of runFilesOf(payload)) {
      if (file.op === "apply" && file.path !== "" && !group.applied.includes(file.path)) group.applied.push(file.path);
    }
  }
  for (const group of groups) {
    const summary = group.events.map((row) => row.summary.trim()).find((text) => text !== "") ?? "";
    group.title = short(
      firstLine(group.objective) || firstLine(group.brief) || firstLine(group.report) || firstLine(group.error) || summary,
    );
    group.state = group.state ?? (group.request === null ? null : "running");
  }
  return groups;
}

function delegationDiffOf(group: Delegation): { patch?: string; oldValue?: string; newValue?: string } | null {
  for (const row of group.events) {
    const p = payloadOf(row);
    if (!p) continue;
    const diff = firstText(p, "patch", "diff");
    if (diff !== "") return { patch: diff };
    if (typeof p.oldValue === "string" && typeof p.newValue === "string") {
      return { oldValue: p.oldValue, newValue: p.newValue };
    }
    const text = firstText(p, "output", "input");
    if (/^(diff --git |--- |\+\+\+ |@@ )/m.test(text)) return { patch: text };
  }
  if (/^(diff --git |--- |\+\+\+ |@@ )/m.test(group.report)) {
    return { patch: group.report };
  }
  return null;
}

function TargetBadges(props: { target: Payload | null }) {
  const runtime = props.target === null ? "" : asText(props.target.runtime);
  const model = props.target === null ? "" : asText(props.target.model);
  return (
    <>
      {runtime === "" ? null : <Badge text={runtime} />}
      {model === "" ? null : <Badge text={model} />}
    </>
  );
}

const reportIssueTone = (d: Delegation): "bad" | "warn" | null => {
  if (d.contractFailures.length > 0 || d.validationErrors.length > 0) return "bad";
  if (d.reportChecked === false || d.repairs.length > 0) return "warn";
  return null;
};

function State(props: { delegation: Delegation }) {
  const d = (): Delegation => props.delegation;
  const state = (): DelegationState | null => d().state;
  if (state() === "refused") return <Badge tone="warn" icon="ShieldAlert" text={t("state.refused")} />;
  if (state() === "error") return <Badge tone="bad" icon="TriangleAlert" text={t("tui.section.error")} />;
  if (state() === "report") {
    const tone = (): "ok" | "warn" | "bad" => {
      const issue = reportIssueTone(d());
      return issue === null ? "ok" : issue;
    };
    const icon = (): IconName => (tone() === "ok" ? "CheckCircle2" : tone() === "bad" ? "TriangleAlert" : "CircleAlert");
    return <Badge tone={tone()} icon={icon()} text={t("delegation.report")} />;
  }
  if (state() === "running") {
    const seconds = Math.max(0, Math.round((d().lastAt - d().at) / 1000));
    return <Badge tone="primary" icon="Loader2" text={fill(t("delegation.running"), { s: seconds })} />;
  }
  return null;
}

function IssueBadges(props: { delegation: Delegation }) {
  const d = (): Delegation => props.delegation;
  return (
    <>
      {d().reportChecked === false ? <Badge tone="warn" icon="CircleAlert" text={t("delegation.unverified")} /> : null}
      {d().contractFailures.length > 0 || d().validationErrors.length > 0 ? (
        <Badge tone="bad" icon="TriangleAlert" text={t("tui.section.error")} />
      ) : null}
      {d().repairs.length > 0 ? <Badge tone="warn" icon="RotateCcw" text={t("app.viewErrorRetry")} /> : null}
    </>
  );
}

function RunEntry(props: {
  row: TaskEventRow;
  title: string;
  body: string;
  args: string;
  openList: string[];
  onToggle: (next: string[]) => void;
}) {
  const icon = (): IconName => {
    if (props.row.kind === "specialist.init") return "Bot";
    if (props.row.kind === "specialist.thinking") return "Brain";
    if (props.row.kind.startsWith("specialist.tool.")) return "Wrench";
    if (props.row.kind === "specialist.unknown") return "TriangleAlert";
    return "MessageSquareText";
  };
  const itemVal = `entry-${props.row.id}`;
  const isTool = props.row.kind.startsWith("specialist.tool.");
  const hasPayloadDetail = props.body !== "" || props.args !== "";

  return (
    <View class="border-b border-border/40 py-1.5 last:border-b-0" accessibilityLabel={`delegation-run-entry ${props.row.id}`}>
      {isTool && hasPayloadDetail ? (
        <Accordion multiple value={props.openList} onChange={(e) => props.onToggle(e.value)}>
          <AccordionItem value={itemVal}>
            <AccordionHeader level={4}>
              <AccordionTrigger
                accessibilityLabel={`delegation-tool-toggle ${props.row.id}`}
                class={`w-full flex-row items-center gap-1.5 py-0.5 text-start hover:bg-accent/30 ${FOCUS} ${round("chip")}`}
              >
                <Glyph name={icon()} size={GLYPH_SIZE.badge} tone="neutral" />
                <Text class="line-clamp-1 min-w-0 flex-1 text-xs font-medium text-foreground">{props.title}</Text>
                <Text class="font-mono text-xs tabular-nums text-muted-foreground">{fmtClock(props.row.at)}</Text>
                <Glyph
                  name={props.openList.includes(itemVal) ? "ChevronDown" : "ChevronRight"}
                  size={GLYPH_SIZE.badge}
                  tone="neutral"
                />
              </AccordionTrigger>
            </AccordionHeader>
            <AccordionPanel reveal accessibilityLabel={props.title}>
              <View class="mt-1 gap-1 pl-4">
                {props.args === "" ? null : (
                  <View class="gap-0.5">
                    <Text class="text-xs uppercase tracking-wide text-muted-foreground">{t("chat.arguments")}</Text>
                    <Text class="font-mono text-xs text-muted-foreground">{props.args}</Text>
                  </View>
                )}
                {props.body === "" ? null : (
                  <View class="gap-0.5">
                    <Text class="text-xs uppercase tracking-wide text-muted-foreground">{t("chat.result")}</Text>
                    <Text class="font-mono text-xs text-foreground">{props.body}</Text>
                  </View>
                )}
              </View>
            </AccordionPanel>
          </AccordionItem>
        </Accordion>
      ) : (
        <View class="gap-0.5">
          <View class="flex-row items-center gap-1.5">
            <Glyph
              name={icon()}
              size={GLYPH_SIZE.badge}
              tone={props.row.kind === "specialist.unknown" ? "warning" : "neutral"}
            />
            <Text class="line-clamp-1 min-w-0 flex-1 text-xs text-foreground">{props.title}</Text>
            <Text class="font-mono text-xs tabular-nums text-muted-foreground">{fmtClock(props.row.at)}</Text>
          </View>
          {props.body === "" ? null : <Text class="pl-4 font-mono text-xs text-muted-foreground">{props.body}</Text>}
        </View>
      )}
    </View>
  );
}

const entriesOf = (group: Delegation): { row: TaskEventRow; title: string; body: string; args: string }[] => {
  const showReasoning = settings().showReasoning !== false;
  return group.events.flatMap((row) => {
    if (row.kind === "specialist.repair" || row.kind === "contract.failed") return [];
    if (!showReasoning && (row.kind === "specialist.thinking" || row.kind === "thinking")) return [];
    const payload = payloadOf(row);
    const args = payload === null ? "" : clip(firstText(payload, "input", "args", "request"), BODY_MAX);
    const body = payload === null ? "" : clip(firstText(payload, "output", "result", "text", "error"), BODY_MAX);
    const title = short(row.summary.trim() || firstLine(body || args));
    return title === "" && body === "" && args === "" ? [] : [{ row, title: title === "" ? firstLine(body || args) : title, body, args }];
  });
};

function filesOf(group: Delegation): { copiedIn: string[]; read: string[]; written: string[]; applied: string[] } {
  const rows: FileRow[] =
    group.reportFiles.length > 0 ? group.reportFiles : group.events.flatMap((row) => runFilesOf(payloadOf(row)));
  const read = new Set<string>();
  const written = new Set<string>();
  for (const file of rows) {
    if (file.path === "") continue;
    if (file.op === "read") read.add(file.path);
    else if (file.op === "write") written.add(file.path);
  }
  return { copiedIn: group.copiedIn, read: [...read], written: [...written], applied: group.applied };
}

function FileList(props: { icon: IconName; title: string; paths: string[]; tone: "primary" | "success" | "warning" | "violet" }) {
  return (
    <View class="min-w-0 flex-1 gap-1 py-1">
      <View class="flex-row items-center gap-1.5">
        <Glyph name={props.icon} size={GLYPH_SIZE.badge} tone={props.tone} />
        <Text class="text-xs font-medium text-muted-foreground">{props.title}</Text>
        <Text class="font-mono text-xs tabular-nums text-muted-foreground">{props.paths.length}</Text>
      </View>
      {props.paths.map((path) => (
        <Tip tip={<HintBox text={path} wide />} class="min-w-0">
          <Text class="line-clamp-1 min-w-0 font-mono text-xs text-foreground">{path}</Text>
        </Tip>
      ))}
    </View>
  );
}

function ContextList(props: { icon: IconName; title: string; items: string[]; label: string; mono?: boolean }) {
  if (props.items.length === 0) return null;
  return (
    <View class="gap-0.5" accessibilityLabel={props.label}>
      <View class="flex-row items-center gap-1.5">
        <Glyph name={props.icon} size={GLYPH_SIZE.badge} tone="neutral" />
        <Text class="text-xs text-muted-foreground">{props.title}</Text>
      </View>
      {props.items.map((item) => (
        <View class="min-w-0 flex-row items-start gap-1.5 pl-1">
          <Glyph name="ChevronRight" size={GLYPH_SIZE.badge} tone="neutral" />
          <Text class={`min-w-0 flex-1 text-xs text-foreground ${props.mono === true ? "font-mono" : ""}`}>{item}</Text>
        </View>
      ))}
    </View>
  );
}

function ExcerptList(props: { excerpts: ContextExcerpt[]; label: string }) {
  if (props.excerpts.length === 0) return null;
  return (
    <View class="gap-0.5" accessibilityLabel={props.label}>
      <View class="flex-row items-center gap-1.5">
        <Glyph name="Code2" size={GLYPH_SIZE.badge} tone="neutral" />
        <Text class="text-xs text-muted-foreground">{t("delegation.excerpts")}</Text>
      </View>
      {props.excerpts.map((excerpt) => (
        <Text class="min-w-0 pl-1 font-mono text-xs text-foreground">
          {`${excerpt.path}:${excerpt.startLine}-${excerpt.endLine}${excerpt.note === "" ? "" : ` — ${excerpt.note}`}`}
        </Text>
      ))}
    </View>
  );
}

function evidenceLabel(evidence: EvidenceRow): string {
  if (evidence.kind === "rea") return evidence.ref === "" ? "" : `${evidence.ref.slice(0, 16)}…`;
  if (evidence.kind === "address") return `${evidence.path}@${evidence.ref}`;
  if (evidence.startLine === 0 && evidence.endLine === 0) return evidence.path;
  return `${evidence.path}:${evidence.startLine}-${evidence.endLine}`;
}

function evidenceFullLabel(evidence: EvidenceRow): string {
  if (evidence.kind === "rea") return evidence.ref;
  if (evidence.kind === "address") return `${evidence.path}@${evidence.ref}`;
  if (evidence.startLine === 0 && evidence.endLine === 0) return evidence.path;
  return `${evidence.path}:${evidence.startLine}-${evidence.endLine}`;
}

function DataLines(props: { lines: string[]; label: string; tone: "warning" | "destructive" }) {
  if (props.lines.length === 0) return null;
  return (
    <View class="gap-1" accessibilityLabel={props.label}>
      {props.lines.map((line) => (
        <View class="min-w-0 flex-row items-start gap-1.5">
          <Glyph
            name={props.tone === "destructive" ? "TriangleAlert" : "CircleAlert"}
            size={GLYPH_SIZE.badge}
            tone={props.tone}
          />
          <Tip tip={<HintBox text={line} wide />} class="min-w-0 flex-1">
            <Text class="font-mono text-xs text-foreground">{line}</Text>
          </Tip>
        </View>
      ))}
    </View>
  );
}

function ContractNotices(props: { delegation: Delegation; id: number }) {
  const repairs = (): RepairRow[] => props.delegation.repairs;
  const failures = (): ContractFailure[] => props.delegation.contractFailures;
  if (repairs().length === 0 && failures().length === 0) return null;
  return (
    <View class={`gap-2 ${insetCard()}`} accessibilityLabel={`delegation-contract ${props.id}`}>
      {repairs().map((repair, index) => (
        <View class="gap-1" accessibilityLabel={`delegation-repair ${props.id}-${index}`}>
          <View class="flex-row flex-wrap items-center gap-1.5">
            <Badge tone="warn" icon="RotateCcw" text={t("app.viewErrorRetry")} />
            {repair.attempt > 0 ? (
              <Text class="font-mono text-xs tabular-nums text-muted-foreground">{`#${repair.attempt}`}</Text>
            ) : null}
          </View>
          <DataLines
            lines={repair.errors}
            label={`delegation-repair-errors ${props.id}-${index}`}
            tone="warning"
          />
        </View>
      ))}
      {failures().map((failure, index) => (
        <View class="gap-1" accessibilityLabel={`delegation-contract-failure ${props.id}-${index}`}>
          <Badge tone="bad" icon="TriangleAlert" text={t("tui.section.error")} />
          <DataLines
            lines={contractFailureLines(failure)}
            label={`delegation-contract-problems ${props.id}-${index}`}
            tone="destructive"
          />
        </View>
      ))}
    </View>
  );
}

function ReportValidation(props: { delegation: Delegation; id: number }) {
  const reason = (): string => props.delegation.reportReason;
  const errors = (): string[] => props.delegation.validationErrors;
  const unverified = (): boolean => props.delegation.reportChecked === false;
  if (!unverified() && reason() === "" && errors().length === 0) return null;
  return (
    <View class="gap-1.5" accessibilityLabel={`delegation-validation ${props.id}`}>
      {unverified() ? <Badge tone="bad" icon="CircleAlert" text={t("delegation.unverified")} /> : null}
      {reason() === "" ? null : (
        <View class="min-w-0 flex-row items-start gap-1.5">
          <Glyph name="CircleAlert" size={GLYPH_SIZE.badge} tone="warning" />
          <Tip tip={<HintBox text={reason()} wide />} class="min-w-0 flex-1">
            <Text class="font-mono text-xs text-muted-foreground">{reason()}</Text>
          </Tip>
        </View>
      )}
      {errors().length === 0 ? null : (
        <View class="gap-1">
          <View class="flex-row items-center gap-1.5">
            <Glyph name="TriangleAlert" size={GLYPH_SIZE.badge} tone="destructive" />
            <Text class="text-xs font-semibold uppercase tracking-wide text-muted-foreground">
              {t("tui.section.error")}
            </Text>
          </View>
          <DataLines
            lines={errors()}
            label={`delegation-validation-errors ${props.id}`}
            tone="destructive"
          />
        </View>
      )}
    </View>
  );
}

function EvidenceLine(props: { evidence: EvidenceRow; id: number; index: number }) {
  const kind = (): "lines" | "address" | "rea" =>
    props.evidence.kind === "rea" ? "rea" : props.evidence.kind === "address" ? "address" : "lines";
  const icon = (): IconName => (kind() === "rea" ? "ShieldCheck" : kind() === "address" ? "Code2" : "FileText");
  const tone = (): "primary" | "success" | "bad" =>
    !props.evidence.checked ? "bad" : kind() === "rea" ? "primary" : "success";
  const state = (): string => {
    if (!props.evidence.checked) return t("delegation.unverified");
    if (kind() === "rea")
      return props.evidence.ref.startsWith("unk_") ? t("delegation.evidenceReaUnknown") : t("delegation.evidenceRea");
    return t("delegation.inPackage");
  };
  const label = (): string => evidenceLabel(props.evidence);
  const showReason = (): boolean => !props.evidence.checked && props.evidence.reason !== "";
  return (
    <View class="gap-1" accessibilityLabel={`delegation-evidence-row ${props.id}-${props.index}`}>
      <View class="flex-row items-start gap-1.5">
        <Glyph
          name={icon()}
          size={GLYPH_SIZE.badge}
          tone={kind() === "rea" ? "violet" : kind() === "address" ? "primary" : "neutral"}
        />
        <Badge tone={tone()} text={state()} />
        {label() === "" ? null : (
          <Tip text={evidenceFullLabel(props.evidence)} wide class="shrink-0">
            <Text class="font-mono text-xs text-primary">{label()}</Text>
          </Tip>
        )}
        <Text class="min-w-0 flex-1 text-xs text-foreground">{props.evidence.claim}</Text>
      </View>
      {showReason() ? (
        <View class="min-w-0 flex-row items-start gap-1.5 pl-4" accessibilityLabel={`delegation-evidence-reason ${props.id}-${props.index}`}>
          <Glyph name="CircleAlert" size={GLYPH_SIZE.badge} tone="warning" />
          <Tip tip={<HintBox text={props.evidence.reason} wide />} class="min-w-0 flex-1">
            <Text class="font-mono text-xs text-muted-foreground">{props.evidence.reason}</Text>
          </Tip>
        </View>
      ) : null}
    </View>
  );
}

function DelegationSpanTree(props: { delegation: Delegation }) {
  const events = () => props.delegation.events;
  if (events().length === 0) return null;
  const items = (): TreeItem[] => [
    {
      id: `root:${props.delegation.id}`,
      label: props.delegation.title || t("delegation.specialist"),
      children: events().map((ev, idx) => ({
        id: `span:${ev.id}:${idx}`,
        label: ev.summary || ev.kind,
      })),
    },
  ];
  const eventMap = () => new Map(events().map((ev, idx) => [`span:${ev.id}:${idx}`, ev]));
  return (
    <Tree
      accessibilityLabel={`delegation-tree ${props.delegation.id}`}
      items={items()}
      defaultExpanded={[`root:${props.delegation.id}`]}
      style={{ height: Math.max(48, Math.min(180, (events().length + 1) * 26)) }}
      itemClass={`h-6 flex-row items-center gap-1.5 px-1.5 hover:bg-accent/40 ${round("chip")}`}
      renderItem={(entry: TreeEntry) => {
        const ev = eventMap().get(entry.id);
        return (
          <View class="min-w-0 flex-1 flex-row items-center gap-1.5" style={{ paddingLeft: entry.depth * 12 }}>
            <Glyph name={ev ? "Activity" : "Bot"} size={GLYPH_SIZE.badge} tone={ev ? "neutral" : "violet"} />
            <Text class="min-w-0 flex-1 truncate font-mono text-xs text-foreground">{entry.label}</Text>
            {ev ? (
              <Text class="font-mono text-xs tabular-nums text-muted-foreground">{fmtClock(ev.at)}</Text>
            ) : null}
          </View>
        );
      }}
    />
  );
}

export function DelegationCard(props: { delegation: Delegation; keyPrefix?: string }) {
  const group = (): Delegation => props.delegation;
  const entries = (): ReturnType<typeof entriesOf> => entriesOf(group());
  const files = (): ReturnType<typeof filesOf> => filesOf(group());
  const context = (): Payload | null => group().context;
  const mode = (): string => asText(context()?.mode).trim();
  const questions = (): string[] => textList(context()?.questions);
  const constraints = (): string[] => textList(context()?.constraints);
  const environment = (): string[] => textList(context()?.environment);
  const excerpts = (): ContextExcerpt[] => excerptsOf(context());
  const contextObjective = (): string => contextObjectiveOf(context()) || group().objective;
  const contextFiles = (): string[] => contextFilesOf(context());
  const reportFormat = (): string => reportFormatOf(context());
  const contextShown = (): boolean =>
    group().brief !== "" ||
    contextObjective() !== "" ||
    contextFiles().length > 0 ||
    reportFormat() !== "" ||
    questions().length > 0 ||
    constraints().length > 0 ||
    environment().length > 0 ||
    excerpts().length > 0;
  const id = (): number => group().id;
  const key = (): string => `${props.keyPrefix ?? ""}${id()}`;
  const hasUsage = (): boolean => group().tokensIn > 0 || group().tokensOut > 0 || group().costUsd > 0;
  const startsOpen = (): boolean => settings().delegationsOpen !== false;
  const open = (): boolean => toggled()[key()] ?? startsOpen();
  const runOpen = (): boolean => runs()[key()] ?? true;
  const activeTab = (): CardTab => cardTabs()[key()] ?? "timeline";
  const setTab = (tab: CardTab) => cardTabs.set({ ...cardTabs(), [key()]: tab });
  const diffData = () => delegationDiffOf(group());
  const hasReportMeta = (): boolean =>
    group().validationErrors.length > 0 || group().reportReason !== "" || group().reportChecked === false;
  const hasOutput = () => group().report !== "" || group().produced.length > 0;
  const empty = (): boolean =>
    group().error === "" &&
    !contextShown() &&
    group().report === "" &&
    group().produced.length === 0 &&
    entries().length === 0 &&
    files().copiedIn.length === 0 &&
    files().read.length === 0 &&
    files().written.length === 0 &&
    files().applied.length === 0 &&
    group().evidence.length === 0 &&
    !hasReportMeta() &&
    group().repairs.length === 0 &&
    group().contractFailures.length === 0;

  return (
    <Collapsible
      open={open()}
      class={`overflow-hidden border border-border bg-card ${round("card")}`}
      content={
        <View class="gap-2.5 border-t border-border p-3" accessibilityLabel={`delegation-detail ${id()}`}>
          <View class="flex-row flex-wrap items-center justify-between gap-2">
            <View class="flex-row flex-wrap items-center gap-3">
              {group().lastAt > 0 ? (
                <Text class="text-xs tabular-nums text-muted-foreground">{fmtDate(group().lastAt)}</Text>
              ) : null}
              {group().tokensIn > 0 || group().tokensOut > 0 ? (
                <Text
                  class="font-mono text-xs tabular-nums text-muted-foreground"
                  accessibilityLabel={`delegation-tokens ${id()}`}
                >
                  {`${t("task.tokens")}: ${fmtTokens(group().tokensIn)} → ${fmtTokens(group().tokensOut)}`}
                </Text>
              ) : null}
              {group().costUsd > 0 ? (
                <Text
                  class="font-mono text-xs tabular-nums text-muted-foreground"
                  accessibilityLabel={`delegation-cost ${id()}`}
                >
                  {`${t("task.cost")}: ${fmtUsd(group().costUsd)}`}
                </Text>
              ) : null}
            </View>
            {!empty() ? (
              <Tabs
                orientation="horizontal"
                accessibilityLabel={`delegation-tabs ${id()}`}
                class={`inline-flex flex-row items-center gap-0.5 bg-muted/60 p-0.5 ${round("control")}`}
                indicatorClass={`inset-y-0.5 bg-background shadow-sm ${round("chip")}`}
              >
                {(["timeline", ...(hasOutput() ? (["output"] as const) : []), ...(diffData() ? (["diff"] as const) : [])] as const).map(
                  (tabKey) => {
                    const selected = () => activeTab() === tabKey;
                    const label =
                      tabKey === "timeline" ? t("builder.activity") : tabKey === "output" ? t("chat.result") : t("delegation.patch");
                    return (
                      <Tab
                        accessibilityLabel={`delegation-tab-${tabKey} ${id()}`}
                        selected={selected()}
                        onPress={() => setTab(tabKey)}
                        class={`px-2 py-0.5 text-xs font-medium hover:bg-accent/40 ${FOCUS} ${DISABLED} ${round("chip")}`}
                      >
                        <Text class={`text-xs font-medium ${selected() ? "text-foreground" : "text-muted-foreground"}`}>
                          {label}
                        </Text>
                      </Tab>
                    );
                  },
                )}
              </Tabs>
            ) : null}
          </View>

          {group().error === "" ? null : (
            <ErrorBanner compact text={group().error} label={`delegation-error ${id()}`} />
          )}

          <ContractNotices delegation={group()} id={id()} />

          {activeTab() === "diff" && diffData() ? (
            <DiffView
              accessibilityLabel={`delegation-diff ${id()}`}
              patch={diffData()!.patch}
              oldValue={diffData()!.oldValue}
              newValue={diffData()!.newValue}
              layout="unified"
              inline="wordAlt"
              indicators="bars"
              lineNumbers
              background
              class={`h-64 w-full overflow-hidden border border-border/60 bg-input ${round("control")}`}
            />
          ) : activeTab() === "output" ? (
            <View class="gap-2" accessibilityLabel={`delegation-output-tab ${id()}`}>
              <ReportValidation delegation={group()} id={id()} />
              {group().report === "" ? null : (
                <TextView markdown={group().report} selectable class="text-sm text-foreground" />
              )}
              {group().produced.length === 0 ? null : (
                <FileList icon="FilePenLine" tone="warning" title={t("delegation.written")} paths={group().produced} />
              )}
            </View>
          ) : (
            <View class="gap-2.5">
              {!contextShown() ? null : (
                <View class="gap-1.5" accessibilityLabel={`delegation-context ${id()}`}>
                  <Section icon="FileText" text={t("delegation.context")} tone="violet" size={GLYPH_SIZE.section} />
                  {group().brief === "" ? null : (
                    <View class="gap-0.5">
                      {group()
                        .brief.split("\n")
                        .filter((line) => line.trim() !== "")
                        .map((line) => (
                          <Text class="text-xs text-muted-foreground">{line}</Text>
                        ))}
                    </View>
                  )}
                  <ContextList
                    icon="Target"
                    title={t("task.goalObjective")}
                    items={contextObjective() === "" ? [] : [contextObjective()]}
                    label={`delegation-objective ${id()}`}
                  />
                  <ContextList
                    icon="FileText"
                    title={t("tui.section.files")}
                    items={contextFiles()}
                    label={`delegation-context-files ${id()}`}
                    mono
                  />
                  {reportFormat() === "" ? null : (
                    <CollapsibleSection
                      title={t("delegation.report")}
                      icon="FileText"
                      inset
                      label={`delegation-report-format ${id()}`}
                      triggerLabel={`delegation-report-format-toggle ${id()}`}
                      contentClass="gap-1 border-t border-border/60 p-2.5"
                    >
                      {reportFormat()
                        .split("\n")
                        .filter((line) => line.trim() !== "")
                        .map((line) => (
                          <Text class="font-mono text-xs text-muted-foreground">{line}</Text>
                        ))}
                    </CollapsibleSection>
                  )}
                  <ContextList
                    icon="MessageSquareText"
                    title={t("delegation.questions")}
                    items={questions()}
                    label={`delegation-questions ${id()}`}
                  />
                  <ContextList
                    icon="ShieldCheck"
                    title={t("delegation.constraints")}
                    items={constraints()}
                    label={`delegation-constraints ${id()}`}
                  />
                  <ContextList
                    icon="Server"
                    title={t("delegation.environment")}
                    items={environment()}
                    label={`delegation-environment ${id()}`}
                  />
                  <ExcerptList excerpts={excerpts()} label={`delegation-excerpts ${id()}`} />
                </View>
              )}

              {entries().length === 0 ? null : (
                <CollapsibleSection
                  title={fill(t("delegation.run"), { state: entries().length })}
                  inset
                  open={runOpen()}
                  onOpenChange={(next) => runs.set({ ...runs(), [key()]: next })}
                  triggerLabel={`delegation-run ${id()}`}
                  contentClass="gap-1.5 border-t border-border/60 px-2.5 py-2"
                >
                  <DelegationSpanTree delegation={group()} />
                  <View class="border-t border-border/40 pt-1" accessibilityLabel={`delegation-run-entries ${id()}`}>
                    {entries().map((entry) => (
                      <RunEntry
                        row={entry.row}
                        title={entry.title}
                        body={entry.body}
                        args={entry.args}
                        openList={openToolArgs()[key()] ?? []}
                        onToggle={(next) => openToolArgs.set({ ...openToolArgs(), [key()]: next })}
                      />
                    ))}
                  </View>
                </CollapsibleSection>
              )}

              {files().copiedIn.length === 0 &&
              files().read.length === 0 &&
              files().written.length === 0 &&
              files().applied.length === 0 ? null : (
                <View class="gap-2 border-t border-border/50 pt-2" accessibilityLabel={`delegation-files ${id()}`}>
                  <View class="flex-row flex-wrap gap-3">
                    <FileList icon="Copy" tone="primary" title={t("delegation.copiedIn")} paths={files().copiedIn} />
                    <FileList icon="Eye" tone="success" title={t("delegation.read")} paths={files().read} />
                  </View>
                  <View class="flex-row flex-wrap gap-3 border-t border-border/40 pt-1.5">
                    <FileList icon="FilePenLine" tone="warning" title={t("delegation.written")} paths={files().written} />
                    <FileList icon="Check" tone="violet" title={t("delegation.applied")} paths={files().applied} />
                  </View>
                </View>
              )}

              {group().report === "" && group().produced.length === 0 && !hasReportMeta() ? null : (
                <View class="gap-1 border-t border-border/50 pt-2" accessibilityLabel={`delegation-report ${id()}`}>
                  {group().report === "" && !hasReportMeta() ? null : (
                    <>
                      <Section icon="FileText" text={t("delegation.report")} tone="violet" size={GLYPH_SIZE.section} />
                      <ReportValidation delegation={group()} id={id()} />
                      {group().report === "" ? null : (
                        <TextView markdown={group().report} selectable class="text-sm text-foreground" />
                      )}
                    </>
                  )}
                  {group().produced.length === 0 ? null : (
                    <FileList icon="FilePenLine" tone="warning" title={t("delegation.written")} paths={group().produced} />
                  )}
                </View>
              )}

              {group().evidence.length === 0 ? null : (
                <View class="gap-1 border-t border-border/50 pt-2" accessibilityLabel={`delegation-evidence ${id()}`}>
                  <Section icon="ShieldCheck" text={t("delegation.evidence")} tone="violet" size={GLYPH_SIZE.section} />
                  {group().evidence.map((entry, index) => (
                    <EvidenceLine evidence={entry} id={id()} index={index} />
                  ))}
                </View>
              )}

              {empty() ? <Text class="text-xs text-muted-foreground">{t("common.none")}</Text> : null}
            </View>
          )}
        </View>
      }
    >
      <Tip tip={<HintBox text={open() ? t("task.showLess") : t("task.showMore")} />} class="w-full">
        <Button
          accessibilityLabel={`delegation-toggle ${id()}`}
          selected={open()}
          onPress={() => toggled.set({ ...toggled(), [key()]: !open() })}
          class={`w-full flex-col items-stretch gap-1 px-3 py-2 text-start hover:bg-accent/40 ${FOCUS} ${DISABLED}`}
        >
          <View class="flex-row flex-wrap items-center gap-2 min-w-0">
            <Glyph name={open() ? "ChevronDown" : "ChevronRight"} size={GLYPH_SIZE.nav} tone="neutral" />
            <GlyphTile name="Bot" tone="violet" small />
            <Badge tone="primary" text={t("delegation.specialist")} />
            {mode() === "" ? null : <Badge label={`delegation-mode ${id()}`} text={mode()} />}
            <View class="min-w-0 flex-1" />
            <State delegation={group()} />
            <IssueBadges delegation={group()} />
          </View>
          <Text
            accessibilityLabel={`delegation ${id()}`}
            class="line-clamp-2 min-w-0 w-full text-sm font-medium text-foreground"
          >
            {group().title || t("delegation.specialist")}
          </Text>
          <View class="flex-row flex-wrap items-center gap-1.5 min-w-0">
            <TargetBadges target={group().target} />
            {hasUsage() && group().costUsd > 0 ? <Badge text={fmtUsd(group().costUsd)} /> : null}
          </View>
        </Button>
      </Tip>
    </Collapsible>
  );
}

interface DelegationTableRow {
  title: string;
  runtime: string;
  tokens: string;
  cost: string;
  status: string;
}

function stateText(d: Delegation): string {
  if (d.state === null) return "—";
  if (d.state === "report") {
    if (d.contractFailures.length > 0 || d.validationErrors.length > 0) return t("tui.section.error");
    if (d.reportChecked === false) return t("delegation.unverified");
    return t("delegation.report");
  }
  if (d.state === "running") return t("state.running");
  if (d.state === "error") return t("tui.section.error");
  return t("state.refused");
}

function matchesStatus(group: Delegation, filter: StatusFilter): boolean {
  if (filter === "all") return true;
  if (filter === "unverified") return group.reportChecked === false;
  if (filter === "contract") {
    return group.contractFailures.length > 0 || group.repairs.length > 0 || group.validationErrors.length > 0;
  }
  return group.state === filter;
}

function sortDelegations(list: Delegation[], sort: DataTableSort | null): Delegation[] {
  if (sort === null) return list;
  const dir = sort.direction === "ascending" ? 1 : -1;
  return [...list].sort((a, b) => {
    if (sort.key === "title") return a.title.localeCompare(b.title) * dir;
    if (sort.key === "runtime") return asText(a.target?.runtime).localeCompare(asText(b.target?.runtime)) * dir;
    if (sort.key === "tokens") return (a.tokensIn + a.tokensOut - (b.tokensIn + b.tokensOut)) * dir;
    if (sort.key === "cost") return (a.costUsd - b.costUsd) * dir;
    return stateText(a).localeCompare(stateText(b)) * dir;
  });
}

export function Delegations() {
  const track = scopedTrack();
  const project = () => currentProject();
  const recorded = () =>
    delegationsOf(
      eventsFor(selectedTaskId() ?? "").filter((row) => isDelegation(row.kind) || isAppliedPatch(row.kind)),
    );
  const filtered = () => {
    const needle = query().trim().toLowerCase();
    const filter = statusFilter();
    return recorded().filter((group) => {
      if (!matchesStatus(group, filter)) return false;
      if (needle === "") return true;
      const context = group.context;
      const hay = [
        group.title,
        group.brief,
        group.objective,
        group.report,
        group.error,
        group.reportReason,
        ...group.validationErrors,
        ...group.produced,
        asText(context?.mode),
        contextObjectiveOf(context),
        reportFormatOf(context),
        ...contextFilesOf(context),
        ...textList(context?.files),
        ...textList(context?.questions),
        ...textList(context?.constraints),
        ...textList(context?.environment),
        ...excerptsOf(context).map((excerpt) => `${excerpt.path}:${excerpt.startLine}-${excerpt.endLine} ${excerpt.note}`),
        ...group.evidence.map((entry) => `${entry.path} ${entry.ref} ${entry.claim} ${entry.reason}`),
        ...group.repairs.flatMap((repair) => repair.errors),
        ...group.contractFailures.flatMap((failure) => [failure.error, failure.reason, ...failure.problems]),
        ...group.events.map((row) => row.summary),
        ...filesOf(group).copiedIn,
        ...filesOf(group).read,
        ...filesOf(group).written,
        ...filesOf(group).applied,
      ];
      return hay.join(" ").toLowerCase().includes(needle);
    });
  };
  const shown = () => sortDelegations(filtered(), tableSort());

  const statusLabel = (value: StatusFilter): string => {
    if (value === "all") return t("eventLog.agent.all");
    if (value === "running") return t("state.running");
    if (value === "report") return t("delegation.report");
    if (value === "error") return t("tui.section.error");
    if (value === "unverified") return t("delegation.unverified");
    if (value === "contract") return t("asset.contract");
    return t("state.refused");
  };

  const summaryRows = (): DelegationTableRow[] =>
    shown().map((d) => ({
      title: d.title || t("delegation.specialist"),
      runtime: asText(d.target?.runtime) || "—",
      tokens: d.tokensIn + d.tokensOut > 0 ? fmtTokens(d.tokensIn + d.tokensOut) : "—",
      cost: d.costUsd > 0 ? fmtUsd(d.costUsd) : "—",
      status: stateText(d),
    }));

  return (
    <Scroll
      class="min-h-0 flex-1 overflow-hidden"
      contentClass="gap-3 p-3"
      scrollbar={PANEL_SCROLLBAR}
      accessibilityLabel="panel-body-delegations"
      ref={track("dock-body:delegations")}
    >
      <Text class="text-xs leading-snug text-muted-foreground">{t("ux.rebuild.traceSubtitle")}</Text>
      {currentTask() === null || project() === null ? (
        <NoContext icon="Users" text={t("panel.openTask")} label="delegations-empty" />
      ) : (
        <View class="gap-3">
          <View class="gap-2" accessibilityLabel="delegations-recorded">
            <Section icon="History" text={t("task.delegations")} tone="violet" size={GLYPH_SIZE.section} />
            {recorded().length === 0 ? (
              <EmptyState icon="Users" text={t("task.noDelegation")} label="delegations-none" />
            ) : (
              <View class="gap-2.5">
                <ToggleGroup
                  axis="horizontal"
                  class="flex-row flex-wrap gap-1"
                >
                  {STATUS_FILTERS.map((value) => {
                    const active = () => statusFilter() === value;
                    return (
                      <Toggle
                        accessibilityLabel={`delegations-filter ${value}`}
                        pressed={active()}
                        onChange={() => statusFilter.set(value)}
                        class={`h-7 min-h-0 flex-row items-center justify-center border px-2 text-xs font-medium ${round("chip")} ${
                          animated() ? "transition-colors" : ""
                        } ${FOCUS} ${DISABLED} ${
                          active()
                            ? "border-primary bg-primary/15 text-primary"
                            : "border-border/80 bg-input/60 text-muted-foreground hover:bg-accent hover:text-foreground"
                        }`}
                      >
                        <Text class={`text-xs font-medium ${active() ? "text-primary" : "text-muted-foreground"}`}>
                          {statusLabel(value)}
                        </Text>
                      </Toggle>
                    );
                  })}
                </ToggleGroup>

                <View class="min-w-0 flex-row flex-wrap items-center gap-2">
                  <Input
                    accessibilityLabel="delegations-search"
                    value={query()}
                    onChange={(event) => query.set(event.value)}
                    placeholder={t("task.searchReports")}
                    class={`h-8 min-w-36 flex-1 border border-border/80 bg-input px-2.5 text-xs text-foreground hover:border-ring/70 ${FOCUS} ${round("control")}`}
                  />
                  <Text
                    class="shrink-0 font-mono text-xs tabular-nums text-muted-foreground"
                    accessibilityLabel="delegations-shown"
                  >
                    {`${shown().length}/${recorded().length}`}
                  </Text>
                </View>

                {shown().length > 1 ? (
                  <DataTable<DelegationTableRow>
                    accessibilityLabel="delegations-table"
                    class="w-full min-w-0"
                    style={{ height: Math.min(180, shown().length * 32 + 30) }}
                    columns={[
                      { key: "title", title: t("task.delegations"), grow: 1, minWidth: 152, sortable: true },
                      { key: "runtime", title: t("builder.backend"), width: 104, sortable: true },
                      { key: "tokens", title: t("task.tokens"), width: 104, align: "end", sortable: true },
                      { key: "cost", title: t("task.cost"), width: 112, align: "end", sortable: true },
                      { key: "status", title: t("builder.status"), width: 120, sortable: true },
                    ]}
                    data={summaryRows()}
                    sort={tableSort()}
                    onSortChange={(event) => tableSort.set(event.sort)}
                    selection={{
                      row:
                        selectedDelegationId() === null
                          ? null
                          : shown().findIndex((d) => d.id === selectedDelegationId()),
                    }}
                    onRowPress={(event) => {
                      const d = shown()[event.row];
                      if (!d) return;
                      selectedDelegationId.set(d.id);
                      toggled.set({ ...toggled(), [String(d.id)]: true });
                    }}
                    rowHeight={32}
                    headerHeight={28}
                    rowHeader={false}
                    columnSelectable={false}
                    resizableColumns={false}
                    movableColumns={false}
                    stripe
                    horizontalScrollbar
                    classes={{
                      root: `overflow-hidden border border-border/60 bg-card ${round("card")}`,
                      header: "border-b border-border/60 bg-muted/30",
                      headerCell: "px-2",
                      row: "border-b border-border/40 hover:bg-accent/40",
                      rowOdd: "bg-muted/15",
                      rowSelected: "bg-primary/15",
                      cell: "px-2 justify-center",
                    }}
                    renderHeaderCell={(cell: DataTableHeaderCell) => {
                      const right = cell.key === "tokens" || cell.key === "cost";
                      return (
                        <View ref={track(`delegations:header:${cell.key}`)} class={`w-full flex-row items-center gap-1 ${right ? "justify-end" : "justify-start"}`}>
                          <Text ref={track(`delegations:header-text:${cell.key}`)} class="whitespace-nowrap text-xs font-medium uppercase tracking-wide text-muted-foreground">
                            {cell.title}
                          </Text>
                          {cell.sort === "ascending" ? (
                            <Glyph name="ChevronUp" size={GLYPH_SIZE.badge} tone="primary" />
                          ) : cell.sort === "descending" ? (
                            <Glyph name="ChevronDown" size={GLYPH_SIZE.badge} tone="primary" />
                          ) : null}
                        </View>
                      );
                    }}
                    renderCell={(cell: DataTableCell) => {
                      const right = cell.key === "tokens" || cell.key === "cost";
                      if (cell.key === "status") {
                        return (
                          <Text ref={track(`delegations:${cell.row}:status`)} class="w-full whitespace-nowrap text-xs text-foreground">
                            {cell.text}
                          </Text>
                        );
                      }
                      return (
                        <Text
                          class={`line-clamp-1 w-full text-xs ${
                            right ? "text-end font-mono tabular-nums text-muted-foreground" : "text-foreground"
                          }`}
                        >
                          {cell.text}
                        </Text>
                      );
                    }}
                  />
                ) : null}

                {shown().length === 0 ? (
                  <Text class="px-1 py-6 text-center text-xs text-muted-foreground">{t("task.noReport")}</Text>
                ) : null}
                {shown().map((group) => (
                  <DelegationCard delegation={group} />
                ))}
              </View>
            )}
          </View>
        </View>
      )}
    </Scroll>
  );
}
