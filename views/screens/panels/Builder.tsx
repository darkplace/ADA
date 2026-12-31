import { effect, host, Image, List, Scroll, signal, Text, token, untracked, View } from "nsh";
import {
  Accordion, AccordionHeader, AccordionItem, AccordionPanel, AccordionTrigger,
  Button, Carousel, CarouselContent, CarouselItem, CarouselNext, CarouselPrevious,
  DataTable, type DataTableCell, type DataTableHeaderCell,
  Input, Progress, Select, Tab, Tabs, Toggle, ToggleGroup, Toolbar, ToolbarGroup,
  ToolbarSeparator, type SelectEntry,
} from "nsh/base";
import {
  builderBackendError, builderBackendMatches, builderBackendRows, builderBackendState,
  configureBuilderBackend, ensureBuilderBackendStatus, refreshBuilderBackend,
} from "../../builder-backend";
import { builderTab as tab, openBuilderWorkspace, type BuilderTabId } from "../../builder-workspace";
import { mediaFailureOf, mediaPending, mediaPicking, pickMediaFiles } from "../../builder-media";
import { fmtBytes, fmtClock } from "../../format";
import { GLYPH_SIZE, Glyph } from "../../glyph";
import type { IconName } from "../../icons";
import { library, openViewerAsset, refreshLibrary, removeMedia, type LibraryAsset } from "../../library";
import { centerWidth, openPanel } from "../../panels";
import { playProject, playResultFor, playing } from "../../play";
import { gameAssetsLocalReady } from "../../projectview";
import { clearBuilderRejection, go, openProjectCreate, selectedProjectId, selectedTask, settings, snapshot, t } from "../../store";
import type { AcceptanceUnknown, BuilderRound, BuilderRoundCheck, BuilderRun, Claim } from "../../types";
import { SliderField, SelectTrigger, selectItem, selectPopup } from "../../ui/inputs";
import { ActionButton, ActionToolbar, ActionToolbarGroup, DISABLED, FOCUS, HintBox, IconButton, InfoHint, Section, Tip, round, scopedTrack } from "../../ui/kit";
import { Badge, CollapsibleSection, EmptyState, ErrorBanner, StateBadge, Stat, SummaryLine, TonePanel } from "../../ui/surfaces";

const DESTINATIONS = ["auto", "Games", "Apps", "Web", "Console"] as const;
type BuilderDestination = (typeof DESTINATIONS)[number];

export const drafts = signal<Record<string, string>>({});
const mode = signal<Record<string, "clean-room" | "deep">>({});
const destination = signal<Record<string, BuilderDestination>>({});
const stackChoice = signal<Record<string, string>>({});
const backendChoice = signal<Record<string, string>>({});
const rounds = signal<Record<string, number>>({});
const roundsTouched = signal<Record<string, boolean>>({});
const failure = signal<string | null>(null);

const TABS: BuilderTabId[] = ["build", "media"];
const IDEAS = ["idea.create.0", "idea.create.1", "idea.create.2", "idea.create.3", "idea.create.4", "idea.create.5", "idea.create.6", "idea.create.7"] as const;
const GAME_ASSET_IDEA = "idea.create.8";
const ideaKeys = (): readonly string[] => (gameAssetsLocalReady() ? [...IDEAS, GAME_ASSET_IDEA] : IDEAS);

const STATUS_KEYS: Record<string, string> = {
  new: "builder.status.new", inspecting: "builder.status.inspecting", building: "builder.status.building",
  checking: "builder.status.checking", needs_you: "builder.status.needs_you", ready: "builder.status.ready",
  completed: "builder.status.ready", done: "builder.status.ready", stopped: "builder.status.stopped",
  paused: "builder.status.stopped", canceled: "state.cancelled", cancelled: "state.cancelled",
  running: "trace.running", failed: "builder.failed", error: "builder.failed",
  interrupted: "state.interrupted", retrying: "runtime.attention", rate_limited: "runtime.attention",
  backoff: "runtime.attention", quota_exceeded: "goal_budgetLimited", rate_limit_exceeded: "goal_budgetLimited",
  timed_out: "state.interrupted", timeout: "state.interrupted",
};

const statusText = (v: string): string => {
  const k = STATUS_KEYS[v.replaceAll("-", "_").toLowerCase()];
  const txt = k ? t(k) : v;
  return !k || txt === k ? v : txt;
};

const asRecord = (v: unknown): Record<string, unknown> => (v !== null && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : {});
const strOf = (v: unknown): string => (typeof v === "string" ? v : "");
const errorTextOf = (v: unknown): string => {
  if (typeof v === "string") return v.trim();
  const message = asRecord(v).message;
  return typeof message === "string" ? message.trim() : "";
};
const runTone = (status: string): "ok" | "bad" | "warn" | "info" | "neutral" => {
  const normalized = status.replaceAll("-", "_").toLowerCase();
  if (normalized === "running" || normalized === "building" || normalized === "inspecting") return "info";
  if (normalized === "done" || normalized === "ready" || normalized === "completed") return "ok";
  if (normalized === "failed" || normalized === "error") return "bad";
  if (normalized === "cancelled" || normalized === "canceled" || normalized === "interrupted" || normalized === "stopped" || normalized === "paused") return "warn";
  return "neutral";
};

const POPUP_CLASS = () => selectPopup();
const POPUP_ITEM = () => selectItem();
const KIND_ICON: Record<LibraryAsset["kind"], IconName> = { image: "Image", audio: "AudioLines", video: "Film", model: "Box", font: "Type", archive: "Archive", other: "File" };

const MeterBar = (props: { label: string; value?: number; indeterminate?: boolean; color?: string }) => (
  <Progress accessibilityLabel={props.label} indeterminate={props.indeterminate} value={props.value} trackClass="h-1.5 w-full overflow-hidden rounded-full bg-muted" indicatorClass="h-1.5 rounded-full bg-primary" indicatorStyle={props.color ? { backgroundColor: props.color } : undefined} />
);

const roundNumber = (value: number): string => (Number.isInteger(value) ? String(value) : String(Math.round(value * 1000) / 1000));
const roundScoreText = (round: BuilderRound): string =>
  `${round.score === undefined ? "—" : roundNumber(round.score)} / ${round.threshold === undefined ? "—" : roundNumber(round.threshold)}`;
const claimTipText = (claim: Claim): string => {
  const lines = [claim.text];
  if (claim.expected !== undefined || claim.actual !== undefined) {
    lines.push(`${claim.expected ?? ""} → ${claim.actual ?? ""}`);
  }
  if (claim.artifact !== undefined && claim.artifact !== "") lines.push(claim.artifact);
  return lines.join("\n");
};

interface RoundCheckRow {
  kind: string;
  title: string;
  state: string;
  exitCode: string;
}

const roundCheckClasses = () => ({
  root: `overflow-hidden bg-background/40 ${round("control")}`,
  header: "border-b border-border/60 bg-muted/30",
  headerCell: "px-2",
  row: "border-b border-border/40",
  cell: "px-2 justify-center",
});

function RoundChecks(props: { round: BuilderRound; label: string }) {
  const track = scopedTrack();
  const checks = (): BuilderRoundCheck[] => props.round.checks ?? [];
  if (checks().length === 0) return null;
  const rows = (): RoundCheckRow[] =>
    checks().map((check) => ({
      kind: check.kind,
      title: check.title,
      state: check.passed ? t("builder.passed") : t("builder.failed"),
      exitCode: check.exitCode === null || check.exitCode === undefined ? "—" : String(check.exitCode),
    }));
  return (
    <DataTable<RoundCheckRow>
      accessibilityLabel={props.label}
      class="w-full min-w-0"
      style={{ height: Math.max(64, Math.min(180, rows().length * 30 + 30)) }}
      columns={[
        { key: "kind", title: t("settings.nativeTool"), width: 112 },
        { key: "title", title: t("settings.name"), grow: 1, minWidth: 120 },
        { key: "state", title: t("builder.status"), width: 128 },
        { key: "exitCode", title: t("pipeline.exitCode"), width: 144, align: "end" },
      ]}
      data={rows()}
      rowHeight={30}
      headerHeight={28}
      rowHeader={false}
      rowSelectable={false}
      columnSelectable={false}
      resizableColumns={false}
      movableColumns={false}
      stripe
      horizontalScrollbar
      classes={roundCheckClasses()}
      renderHeaderCell={(cell: DataTableHeaderCell) => (
        <View ref={track(`builder-check:header:${cell.key}`)} class={`w-full flex-row items-center gap-1 ${cell.key === "exitCode" ? "justify-end" : "justify-start"}`}>
          <Text ref={track(`builder-check:header-text:${cell.key}`)} class="whitespace-nowrap text-xs font-medium uppercase tracking-wide text-muted-foreground">{cell.title}</Text>
        </View>
      )}
      renderCell={(cell: DataTableCell) => {
        const check = checks()[cell.row];
        if (cell.key === "state" && check !== undefined) {
          return (
            <View ref={track(`builder-check:${cell.row}:state`)} class="w-full min-w-0 flex-row items-center justify-center">
              <Badge tone={check.passed ? "ok" : "bad"} icon={check.passed ? "Check" : "XCircle"} text={cell.text} measure={track(`builder-check:${cell.row}:state-badge`)} />
            </View>
          );
        }
        if (cell.key === "kind") {
          return <Text class="line-clamp-1 font-mono text-xs text-muted-foreground">{cell.text}</Text>;
        }
        if (cell.key === "title" && check?.error) {
          return (
            <Tip tip={<HintBox text={check.error} wide />} class="min-w-0 w-full">
              <Text class="line-clamp-1 text-xs text-foreground">{cell.text}</Text>
            </Tip>
          );
        }
        return (
          <Text class={`line-clamp-1 text-xs ${cell.key === "exitCode" ? "text-end font-mono tabular-nums text-muted-foreground" : "text-foreground"}`}>
            {cell.text}
          </Text>
        );
      }}
    />
  );
}

function RoundDetail(props: { round: BuilderRound; prefix: string }) {
  const round = (): BuilderRound => props.round;
  const claims = (): Claim[] => round().claims ?? [];
  const unknowns = (): AcceptanceUnknown[] => round().unknowns ?? [];
  const artifacts = (): string[] => round().artifacts ?? [];
  return (
    <View class="gap-2" accessibilityLabel={`${props.prefix}-detail ${round().round}`}>
      <View class="flex-row flex-wrap items-center gap-2">
        {round().score === undefined && round().threshold === undefined ? null : (
          <Text class="font-mono text-xs tabular-nums text-foreground">{roundScoreText(round())}</Text>
        )}
        {round().refinable === true ? <Badge tone="info" text={t("asset.promptRefine")} /> : null}
        {round().stopReason ? (
          <Tip tip={<HintBox text={round().stopReason!} wide />} class="min-w-0 flex-1">
            <Text class="line-clamp-1 font-mono text-xs text-muted-foreground">{round().stopReason}</Text>
          </Tip>
        ) : null}
      </View>
      <RoundChecks round={round()} label={`${props.prefix}-checks ${round().round}`} />
      {claims().length === 0 ? null : (
        <View class="gap-1" accessibilityLabel={`${props.prefix}-claims ${round().round}`}>
          <Text class="text-xs font-semibold uppercase tracking-wide text-muted-foreground">{t("task.calls")}</Text>
          {claims().map((claim) => (
            <View class="min-w-0 gap-0.5" accessibilityLabel={`builder-claim ${claim.id}`}>
              <View class="min-w-0 flex-row flex-wrap items-center gap-1.5">
                <Badge tone={claim.passed ? "ok" : "bad"} icon={claim.passed ? "Check" : "XCircle"} text={claim.passed ? t("builder.passed") : t("builder.failed")} />
                <Tip tip={<HintBox text={claimTipText(claim)} wide />} class="min-w-0 flex-1">
                  <Text class="line-clamp-2 text-xs text-foreground">{claim.text}</Text>
                </Tip>
              </View>
              {claim.artifact ? (
                <Tip tip={<HintBox text={claim.artifact} wide />} class="min-w-0">
                  <Text class="line-clamp-1 font-mono text-xs text-muted-foreground">{claim.artifact}</Text>
                </Tip>
              ) : null}
            </View>
          ))}
        </View>
      )}
      {unknowns().length === 0 ? null : (
        <View class="gap-1" accessibilityLabel={`${props.prefix}-unknowns ${round().round}`}>
          <Text class="text-xs font-semibold uppercase tracking-wide text-muted-foreground">{t("project.unknowns")}</Text>
          {unknowns().map((unknown) => (
            <View class="min-w-0 flex-row items-start gap-1.5" accessibilityLabel={`builder-unknown ${unknown.id}`}>
              <Glyph name="TriangleAlert" size={GLYPH_SIZE.badge} tone="warning" />
              <Tip tip={unknown.value ? <HintBox text={unknown.value} wide /> : undefined} class="min-w-0 flex-1">
                <Text class="text-xs text-foreground">{unknown.text}</Text>
              </Tip>
            </View>
          ))}
        </View>
      )}
      {artifacts().length === 0 ? null : (
        <View class="gap-1" accessibilityLabel={`${props.prefix}-artifacts ${round().round}`}>
          <Text class="text-xs font-semibold uppercase tracking-wide text-muted-foreground">{t("tui.section.files")}</Text>
          {artifacts().map((path) => (
            <Tip tip={<HintBox text={path} wide />} class="min-w-0">
              <Text class="line-clamp-1 font-mono text-xs text-muted-foreground">{path}</Text>
            </Tip>
          ))}
        </View>
      )}
    </View>
  );
}

function RoundsList(props: { rounds: BuilderRound[]; prefix: string }) {
  const rounds = (): BuilderRound[] => props.rounds;
  return (
    <View class="gap-1.5" accessibilityLabel={`${props.prefix}-rounds`}>
      {rounds().map((round, index) => (
        <CollapsibleSection
          title={`${t("builder.rounds")} ${round.round + 1}`}
          icon="ShieldCheck"
          inset
          label={`${props.prefix}-round ${round.round}`}
          triggerLabel={`${props.prefix}-round-toggle ${round.round}`}
          defaultOpen={index === rounds().length - 1}
          badge={<Badge tone={round.passed ? "ok" : "bad"} icon={round.passed ? "Check" : "XCircle"} text={round.passed ? t("builder.passed") : t("builder.failed")} />}
          contentClass="gap-2 border-t border-border/60 p-2.5"
        >
          <RoundDetail round={round} prefix={props.prefix} />
        </CollapsibleSection>
      ))}
    </View>
  );
}

export function BuilderView(props: { wide?: boolean }) {
  const id = () => selectedProjectId();
  const backend = () => snapshot().builder?.backend;
  const state = () => (id() ? snapshot().builder?.run?.[id()!] : undefined);
  const run = () => state()?.run;
  const running = () => run()?.status === "running";
  const request = () => drafts()[id() ?? ""] ?? "";

  const builderDefaults = () => settings().builderDefaults as { mode?: string; rounds?: number; backend?: string } | undefined;
  const currentMode = (): "clean-room" | "deep" => mode()[id() ?? ""] ?? (builderDefaults()?.mode === "clean-room" ? "clean-room" : "deep");
  const currentDestination = (): BuilderDestination => destination()[id() ?? ""] ?? "auto";
  const currentRounds = (): number => {
    const pid = id();
    if (pid && rounds()[pid] !== undefined) return rounds()[pid];
    if (typeof builderDefaults()?.rounds === "number") return builderDefaults()!.rounds!;
    return 2;
  };
  const shouldIncludeRounds = (): boolean => Boolean((id() && roundsTouched()[id()!] === true) || typeof builderDefaults()?.rounds === "number");

  const detectedBackends = () => builderBackendRows(backend(), snapshot().detection?.agents);
  const availableBackends = () => detectedBackends().filter((row) => row.available);
  const missingBackends = () => detectedBackends().filter((row) => !row.available);
  const currentStack = (): string => {
    const pid = id();
    const chosen = pid ? stackChoice()[pid] : undefined;
    return chosen !== undefined ? chosen : "auto";
  };
  const currentBackend = (): string => {
    const pid = id();
    const chosen = pid ? backendChoice()[pid] : undefined;
    if (chosen !== undefined) return chosen;
    const fallback = builderDefaults()?.backend;
    if (typeof fallback === "string" && fallback !== "" && fallback !== "auto") {
      const match = availableBackends().find((row) => builderBackendMatches(row, fallback));
      if (match) return match.id;
    }
    return "auto";
  };

  const detectedStacks = () => snapshot().detection?.stacks ?? [];
  const stackByValue = (value: string) => detectedStacks().find((entry) => entry.value === value);
  const stackLabel = (value: string): string => stackByValue(value)?.label || value;
  const destinationLabel = (value: string): string =>
    value === "Games" || value === "Apps" || value === "Web" || value === "Console" ? t(`builder.destination.${value}`) : value;
  const stackName = (): string => (currentStack() === "auto" ? t("builder.auto") : stackLabel(currentStack()));
  const destinationName = (): string => (currentDestination() === "auto" ? t("builder.auto") : destinationLabel(currentDestination()));
  const backendName = (): string => {
    const choice = currentBackend();
    if (choice === "auto") return t("builder.auto");
    const row = detectedBackends().find((entry) => entry.id === choice);
    return row ? row.name : choice;
  };
  const backendState = () => builderBackendState(backend());
  const backendStateText = (): string => {
    const st = backendState();
    if (st === "ready") return t("common.ready");
    if (st === "failed") return t("builder.failed");
    if (st === "missing") return t("builder.settings.unavailable");
    return t("settings.checking");
  };
  const backendStateTone = (): "ok" | "bad" | "neutral" => (backendState() === "ready" ? "ok" : backendState() === "failed" ? "bad" : "neutral");

  const buildPayload = (resume = false): Record<string, unknown> | null => {
    const pid = id();
    if (!pid) return null;
    const payload: Record<string, unknown> = { projectId: pid, request: request().trim() };
    if (mode()[pid] !== undefined || typeof builderDefaults()?.mode === "string") payload.mode = currentMode();
    if (shouldIncludeRounds()) payload.rounds = Math.max(0, Math.min(6, currentRounds()));
    if (currentStack() !== "auto") payload.buildWith = currentStack();
    if (currentBackend() !== "auto") payload.backend = currentBackend();
    if (resume) payload.resume = true;
    return payload;
  };

  const post = (name: string, body: Record<string, unknown>) => {
    if (!id()) return;
    failure.set(null);
    try { host.post(name, body); } catch { failure.set(t("builder.noReply")); }
  };
  const requestRuns = (projectId: string) => {
    if (projectId === "") return;
    try { host.post("builder.runs", { projectId }); } catch { failure.set(t("builder.noReply")); }
  };
  const startBuild = (resume = false) => {
    const pid = id();
    if (!pid || backendState() !== "ready" || running()) return;
    if (!resume && !request().trim()) return;
    const payload = buildPayload(resume);
    if (!payload) return;
    clearBuilderRejection(pid);
    post("builder.start", payload);
  };
  const stopBuild = () => { const pid = id(); if (pid) post("builder.cancel", { projectId: pid }); };

  effect(() => { const pid = id(); if (pid) untracked(() => { ensureBuilderBackendStatus(); requestRuns(pid); }); });
  effect(() => { const pid = id(); if (pid && tab() === "media") untracked(() => { refreshLibrary(); }); });

  if (!id()) {
    return (
      <View class="min-h-0 flex-1 p-4" accessibilityLabel={props.wide === true ? "builder-workspace-body" : "panel-body-builder"}>
        <EmptyState icon="Hammer" text={t("builder.noProject")} label="builder-empty" action={{ label: t("nav.newProject"), icon: "Plus", accessibilityLabel: "builder-new-project", onPress: () => { go("projects"); openProjectCreate(); } }} />
      </View>
    );
  }

  const projectId = id()!;
  const runMessages = () => state()?.messages ?? [];
  const runCalls = () => state()?.calls ?? [];
  const projectRuns = (): BuilderRun[] => (snapshot().builder?.runs ?? []).filter((entry) => entry.projectId === projectId);
  const latestRun = (): BuilderRun | undefined => run() ?? projectRuns()[0];
  const latestRounds = (): BuilderRound[] => latestRun()?.rounds ?? [];
  const hasBuild = (): boolean => Boolean(run() || projectRuns().length > 0 || runMessages().length > 0 || runCalls().length > 0);
  const headerStatus = (): string => latestRun()?.status ?? "new";
  const headerStatusText = (): string => statusText(headerStatus());
  const normalizedStatus = () => headerStatus().replaceAll("-", "_").toLowerCase();
  const runErrorText = (): string => errorTextOf(state()?.error) || errorTextOf(latestRun()?.error);
  const panelErrorText = (): string => failure() ?? runErrorText();
  const isRateLimitedOrQuota = () => ["retrying", "rate_limited", "backoff", "quota_exceeded", "rate_limit_exceeded", "timed_out", "timeout"].includes(normalizedStatus()) || /429|rate.?limit|quota|timed.?out|timeout/i.test(runErrorText());
  const buildName = () => latestRun()?.id || t("builder.newBuild");

  const runProgressInfo = () => {
    const msgs = runMessages();
    for (let i = msgs.length - 1; i >= 0; i--) {
      const m = msgs[i]!;
      if (typeof m.progress === "number" && typeof m.total === "number" && m.total > 0) return { determinate: true, value: Math.min(100, Math.max(0, Math.round((m.progress / m.total) * 100))), readout: `${m.progress}/${m.total}` };
    }
    if (!running() && (normalizedStatus() === "ready" || normalizedStatus() === "completed" || normalizedStatus() === "done")) return { determinate: true, value: 100, readout: "100%" };
    return { determinate: false, value: 0, readout: headerStatusText() };
  };

  const activityItems = () => [
    ...runCalls().map((c) => ({ id: `call:${c.id}`, label: `${c.tool} · ${statusText(c.status)}`, at: c.startedAt })),
    ...runMessages().filter((m) => Boolean(m.text)).map((m) => ({ id: `msg:${m.seq}`, label: m.text, at: m.at })),
  ];
  const lastReply = (): string => {
    const msgs = runMessages();
    for (let i = msgs.length - 1; i >= 0; i--) {
      if (msgs[i]!.text.trim() !== "") return msgs[i]!.text;
    }
    return "";
  };

  const mediaAssets = () => library().assets.filter((asset) => asset.path.replace(/\\/g, "/").includes("/media/generated/"));
  const mediaFailure = () => mediaFailureOf(projectId), mediaBusy = () => mediaPending(projectId) || mediaPicking();

  const stackItems = () => {
    const entryDestination = currentDestination();
    const rows = detectedStacks()
      .filter((entry) => entry.value !== "auto" && (entryDestination === "auto" || entry.destination === entryDestination))
      .map((entry) => ({
        value: entry.value,
        title: entry.label || entry.value,
        group: entry.destination === "" ? undefined : destinationLabel(entry.destination),
      }));
    return [{ value: "auto", title: t("builder.auto") }, ...rows];
  };
  const backendItems = () => [{ value: "auto", title: t("builder.auto") }, ...availableBackends().map((row) => ({ value: row.id, title: row.name }))];
  const selectedStack = () => stackByValue(currentStack());
  const selectDestination = (entry: BuilderDestination): void => {
    destination.set({ ...destination(), [projectId]: entry });
    if (entry !== "auto" && currentStack() !== "auto" && selectedStack()?.destination !== entry) {
      stackChoice.set({ ...stackChoice(), [projectId]: "auto" });
    }
  };
  const selectBackend = (value: string): void => {
    backendChoice.set({ ...backendChoice(), [projectId]: value });
    configureBuilderBackend(value);
  };
  const refreshState = () => {
    clearBuilderRejection(projectId);
    try { host.post("ada.refresh", null); } catch { /* No host */ }
    requestRuns(projectId);
    refreshBuilderBackend();
  };

  const canStart = (): boolean => backendState() === "ready" && !running() && request().trim() !== "";
  const canContinue = (): boolean => backendState() === "ready" && !running() && hasBuild();
  const wideColumns = (): boolean => props.wide === true && centerWidth() >= 720;
  const narrowHeader = (): boolean => props.wide !== true || centerWidth() < 480;

  const backendProblem = () => {
    const current = backend();
    if (current === undefined || current === null || current.state === "ready") return null;
    const detail = builderBackendError(current) || t("builder.backendMissing");
    return (
      <TonePanel
        tone={current.state === "failed" ? "destructive" : "warning"}
        icon="TriangleAlert"
        label="builder-backend-error"
        title={current.state === "failed" ? t("builder.failed") : t("builder.settings.unavailable")}
      >
        <Text class="text-xs text-foreground">{detail}</Text>
      </TonePanel>
    );
  };

  const buildForm = () => (
    <View class="min-w-64 flex-1 gap-3" accessibilityLabel={hasBuild() ? "builder-follow-up" : "builder-new-build"}>
      <View class="flex-row items-center gap-1.5"><Section icon="MessageSquareText" text={hasBuild() ? t("builder.brief") : t("builder.newBuild")} /></View>
      <View class="gap-1.5">
        <Text class="text-xs text-muted-foreground">{t("builder.destination")}</Text>
        <ToggleGroup axis="horizontal" accessibilityLabel="builder-destination-group" class="flex-row flex-wrap gap-1.5">
          {DESTINATIONS.map((entry) => {
            const active = () => currentDestination() === entry;
            return <Toggle accessibilityLabel={`builder-destination-${entry}`} pressed={active()} onChange={() => selectDestination(entry)} class={`h-8 min-h-0 items-center justify-center border px-2.5 text-xs font-medium ${round("chip")} ${FOCUS} ${DISABLED} ${active() ? "border-primary bg-primary/15 text-primary" : "border-border/80 bg-input/60 text-muted-foreground hover:bg-accent hover:text-foreground"}`}><Text class={active() ? "text-xs font-medium text-primary" : "text-xs font-medium text-muted-foreground"}>{entry === "auto" ? t("builder.auto") : t(`builder.destination.${entry}`)}</Text></Toggle>;
          })}
        </ToggleGroup>
      </View>
      <View class="flex-row flex-wrap gap-3">
        <View class="min-w-48 flex-1 gap-1.5">
          <Text class="text-xs text-muted-foreground">{t("builder.stack")}</Text>
          {detectedStacks().length > 0 ? (
            <Select
              accessibilityLabel="builder-stack"
              value={currentStack()}
              items={stackItems()}
              onChange={(e) => { if (e.value !== null) stackChoice.set({ ...stackChoice(), [projectId]: e.value }); }}
              popupClass={POPUP_CLASS()}
              itemClass={POPUP_ITEM()}
              trigger={<SelectTrigger compact value={stackName()} />}
            />
          ) : (
            <View accessibilityLabel="builder-stack-empty" class={`h-8 w-full flex-row items-center border border-border/80 bg-input px-2.5 ${round("control")}`}>
              <Text class="line-clamp-1 min-w-0 flex-1 text-xs text-muted-foreground">{t("builder.unknownStack")}</Text>
            </View>
          )}
        </View>
        <View class="min-w-48 flex-1 gap-1.5">
          <View class="flex-row items-center gap-1">
            <Text class="text-xs text-muted-foreground">{t("builder.backend")}</Text>
            <Badge text={backendStateText()} tone={backendStateTone()} />
          </View>
          <Select
            accessibilityLabel="builder-agent"
            value={currentBackend()}
            items={backendItems()}
            onChange={(e) => { if (e.value !== null) selectBackend(e.value); }}
            popupClass={POPUP_CLASS()}
            itemClass={POPUP_ITEM()}
            trigger={<SelectTrigger compact value={backendName()} />}
          />
        </View>
      </View>
      {selectedStack() && selectedStack()!.capabilities.length > 0 ? (
        <View class="flex-row flex-wrap items-center gap-1.5">
          <Text class="text-xs text-muted-foreground">{t("builder.capabilities")}</Text>
          {selectedStack()!.capabilities.map((capability) => <Badge text={t(`builder.capability.${capability}`)} tone="neutral" />)}
        </View>
      ) : detectedStacks().length === 0 ? <Text class="text-xs text-muted-foreground">{t("builder.unknownStack")}</Text> : null}
      <SliderField label={t("builder.rounds")} hint={t("builder.roundsHint")} accessibilityLabel="builder-rounds" min={0} max={6} step={1} widthClass="w-full" value={currentRounds()} formatValue={(n) => (n === 0 ? t("builder.settings.noRounds") : String(n))} onChange={(n) => { rounds.set({ ...rounds(), [projectId]: n }); roundsTouched.set({ ...roundsTouched(), [projectId]: true }); }} />
      <Input accessibilityLabel="builder-request" multiline value={request()} onChange={(e) => drafts.set({ ...drafts(), [projectId]: e.value })} placeholder={hasBuild() ? t("builder.followUpPlaceholder") : t("builder.requestPlaceholder")} class={`min-h-24 w-full min-w-0 border border-border/80 bg-input px-2.5 py-2 text-xs text-foreground hover:border-ring/70 ${FOCUS} ${round("control")}`} />
      <Select accessibilityLabel="builder-ideas" searchable searchPlaceholder={t("common.search")} value={null} placeholder={t("builder.ideasPlaceholder")} items={ideaKeys().map((key) => ({ value: key, title: t(key) }))} onChange={(e) => { if (e.value) drafts.set({ ...drafts(), [projectId]: t(e.value) }); }} popupClass={POPUP_CLASS()} itemClass={POPUP_ITEM()} searchClass={`mb-1 h-7 w-full border border-border/80 bg-input px-2 text-xs text-foreground ${round("control")} ${FOCUS}`} renderItem={(entry: SelectEntry) => <View accessibilityLabel={`builder-ideas ${entry.value || entry.title}`} class="min-w-0 flex-1 py-0.5"><Text class="text-xs text-popover-foreground">{entry.title}</Text></View>} trigger={<SelectTrigger compact value="" placeholder={t("builder.ideasPlaceholder")} />} />
      <ActionToolbar accessibilityLabel={hasBuild() ? "builder-run-actions" : "builder-new-actions"} class="flex-row flex-wrap items-center gap-2">
        <ActionToolbarGroup class="flex-row flex-wrap items-center gap-2">
          {hasBuild() ? <ActionButton small icon="Play" label={t("builder.play")} accessibilityLabel="builder-play" disabled={running() || playing() === projectId} onPress={() => playProject(projectId)} /> : null}
          <ActionButton small icon="Square" label={t("common.cancel")} accessibilityLabel="builder-stop" disabled={!running()} onPress={stopBuild} />
          {hasBuild() ? <ActionButton small icon="RotateCcw" label={t("builder.continue")} accessibilityLabel="builder-continue" disabled={!canContinue()} onPress={() => startBuild(true)} /> : null}
        </ActionToolbarGroup>
      </ActionToolbar>
      {missingBackends().length > 0 && availableBackends().length > 0 ? <Text class="text-xs text-muted-foreground">{t("builder.backendUnavailable").replace("{count}", String(missingBackends().length))}</Text> : null}
    </View>
  );

  const briefCard = () => (
    <View accessibilityLabel="builder-brief" class={`min-w-64 flex-1 gap-3 border border-border/70 bg-card p-4 ${round("card")}`}>
      <View class="flex-row items-center gap-1.5"><Section icon="FileText" text={t("builder.brief")} /></View>
      <View class="gap-2" accessibilityLabel="builder-brief-summary">
        <SummaryLine label={t("builder.destination")} value={destinationName()} />
        <SummaryLine label={t("builder.stack")} value={stackName()} />
        <SummaryLine label={t("builder.backend")} value={backendName()} />
        <SummaryLine label={t("builder.rounds")} value={currentRounds() === 0 ? t("builder.settings.noRounds") : String(currentRounds())} />
      </View>
      <View class={`bg-background/40 p-2.5 ${round("control")}`}>
        <Text class="min-w-0 max-w-full text-xs leading-relaxed text-foreground" accessibilityLabel="builder-brief-request">{request().trim() || t("builder.briefEmpty")}</Text>
      </View>
      <View class="flex-row flex-wrap items-center gap-2">
        <ActionButton icon="Hammer" label={t("builder.start")} accessibilityLabel="builder-start" primary disabled={!canStart()} onPress={() => startBuild(false)} />
      </View>
    </View>
  );

  const runsSection = () => (
    <View class="gap-2 border-t border-border/60 pt-3" accessibilityLabel="builder-runs">
      <View class="flex-row items-center justify-between gap-2">
        <Section icon="History" text={t("settings.history")} />
        <Text class="text-xs tabular-nums text-muted-foreground">{String(projectRuns().length)}</Text>
      </View>
      {projectRuns().length === 0 ? (
        <Text accessibilityLabel="builder-runs-empty" class="text-xs text-muted-foreground">{t("builder.noActivity")}</Text>
      ) : (
        <View class="gap-1.5">
          {projectRuns().map((entry) => {
            const error = errorTextOf(entry.error);
            return (
              <View accessibilityLabel={`builder-run ${entry.id}`} class={`gap-1 border border-border/60 bg-background/40 px-3 py-2 ${round("control")}`}>
                <View class="min-w-0 flex-row flex-wrap items-center gap-1.5">
                  <Badge text={statusText(entry.status)} tone={runTone(entry.status)} />
                  <Text class="font-mono text-xs text-foreground">{entry.id}</Text>
                  {entry.mode ? <Text class="text-xs text-muted-foreground">{entry.mode}</Text> : null}
                </View>
                <Text class="text-xs tabular-nums text-muted-foreground">{fmtClock(entry.startedAt)}{entry.endedAt ? ` – ${fmtClock(entry.endedAt)}` : ""}</Text>
                {error ? <Text class="text-xs text-destructive">{error}</Text> : null}
                {entry.rounds !== undefined && entry.rounds.length > 0 ? (
                  <CollapsibleSection
                    title={t("builder.checks")}
                    icon="ShieldCheck"
                    inset
                    label={`builder-run-rounds ${entry.id}`}
                    triggerLabel={`builder-run-rounds-toggle ${entry.id}`}
                    contentClass="gap-1.5 border-t border-border/60 p-2"
                  >
                    <RoundsList rounds={entry.rounds} prefix={`builder-history-${entry.id}`} />
                  </CollapsibleSection>
                ) : null}
              </View>
            );
          })}
        </View>
      )}
    </View>
  );

  const buildTab = () => (
    <View class="gap-4">
      {backendProblem()}
      {hasBuild() ? (
        <View class="gap-2.5 border-b border-border/60 pb-3" accessibilityLabel="builder-status-card">
          <View class="flex-row flex-wrap gap-3">
            <Stat label={t("builder.status")} value={headerStatusText()} />
            {latestRun()?.mode ? <Stat label={t("builder.mode")} value={latestRun()!.mode!} /> : null}
          </View>
          <View class="gap-1" accessibilityLabel="builder-run-progress">
            <View class="flex-row items-center justify-between gap-2"><Text class="text-xs text-muted-foreground">{headerStatusText()}</Text><Text class="text-xs tabular-nums text-muted-foreground">{runProgressInfo().readout}</Text></View>
            <MeterBar label="builder-run-progress-bar" indeterminate={!runProgressInfo().determinate} value={runProgressInfo().determinate ? runProgressInfo().value : undefined} color={normalizedStatus() === "failed" ? token("destructive") : undefined} />
          </View>
          {latestRun() === undefined ? null : (
            <View class="gap-1.5" accessibilityLabel="builder-rounds-section">
              {latestRounds().length > 0 ? (
                <RoundsList rounds={latestRounds()} prefix="builder-current" />
              ) : (
                <View class={`bg-background/40 px-3 py-2 ${round("control")}`} accessibilityLabel="builder-rounds-empty">
                  <Text class="text-xs text-muted-foreground">{t("builder.noChecks")}</Text>
                </View>
              )}
            </View>
          )}
        </View>
      ) : null}
      {lastReply() !== "" ? (
        <View class="gap-1 border-b border-border/60 pb-3" accessibilityLabel="builder-last-reply"><Text class="text-xs font-medium text-muted-foreground">{t("builder.said")}</Text><Text class="text-xs leading-relaxed text-foreground">{lastReply()}</Text></View>
      ) : null}
      <View class={wideColumns() ? "flex-row flex-wrap items-start gap-4" : "flex-col gap-4"}>
        {buildForm()}
        {briefCard()}
      </View>
      <Accordion value={["activity"]} class="border-t border-border/60 pt-2" accessibilityLabel="builder-live-accordion">
        <AccordionItem value="activity">
          <AccordionHeader level={3} class="min-w-0 flex-row items-center gap-1">
            <AccordionTrigger accessibilityLabel="builder-activity-accordion-toggle" class={`min-w-0 flex-1 flex-row items-center gap-2 py-1.5 text-start hover:bg-accent/40 ${FOCUS} ${round("control")}`}><Glyph name="Activity" size={GLYPH_SIZE.badge} tone="neutral" /><Text class="min-w-0 flex-1 truncate text-xs font-medium text-foreground">{t("builder.did")}</Text><Text class="shrink-0 text-xs tabular-nums text-muted-foreground">{String(activityItems().length)}</Text></AccordionTrigger>
            <IconButton icon="RefreshCw" label="builder-activity-refresh" hint={t("common.refresh", "refreshAction")} size={GLYPH_SIZE.badge} onPress={() => requestRuns(projectId)} />
          </AccordionHeader>
          <AccordionPanel reveal class="pt-1">
            <List viewport="parent" accessibilityLabel="builder-activity-list" each={activityItems()} keyExtractor={(item) => item.id} contentClass="gap-1.5" empty={<Text class="py-1 text-xs text-muted-foreground">{t("builder.noActivity")}</Text>}>
              {(item) => <View class="flex-row items-start justify-between gap-2 border-b border-border/40 pb-1 last:border-b-0"><Text class="min-w-0 flex-1 text-xs leading-snug text-foreground">{item().label}</Text>{item().at !== undefined ? <Text class="shrink-0 text-xs tabular-nums text-muted-foreground">{fmtClock(item().at!)}</Text> : null}</View>}
            </List>
          </AccordionPanel>
        </AccordionItem>
      </Accordion>
      {runsSection()}
      {playResultFor(projectId)?.kind === "error" ? <ErrorBanner label="builder-play-error" text={playResultFor(projectId)?.text ?? ""} compact /> : null}
      {playResultFor(projectId)?.kind === "running" ? <TonePanel tone="info" icon="Play" label="builder-play-notice"><Text class="text-xs text-foreground">{playResultFor(projectId)?.text ?? ""}</Text></TonePanel> : null}
    </View>
  );

  const mediaSection = () => (
    <View class={`gap-3 border border-border/70 bg-card p-3 ${round("card")}`}>
      <View class="gap-2" accessibilityLabel="builder-media">
        <View class="flex-row flex-wrap items-center justify-between gap-2"><View class="min-w-0 flex-row items-center gap-1.5"><Section icon="Images" text={t("builder.media")} /><Text class="min-w-0 text-xs text-muted-foreground">{t("builder.mediaCount").replace("{count}", String(mediaAssets().length))}</Text></View><View class="min-w-0 flex-row flex-wrap items-center gap-1"><ActionButton small icon="Paperclip" label={t("builder.mediaAdd")} accessibilityLabel="builder-media-add" disabled={mediaBusy()} onPress={() => pickMediaFiles(projectId, selectedTask()?.id ?? null)} /><IconButton icon="RefreshCw" label="builder-media-refresh" hint={t("common.refresh", "refreshAction")} size={GLYPH_SIZE.action} onPress={() => refreshLibrary()} /></View></View>
        {mediaAssets().length === 0 ? <Text accessibilityLabel="builder-media-empty" class="text-xs text-muted-foreground">{t("builder.mediaEmpty")}</Text> : (
          <Carousel accessibilityLabel="builder-media-carousel" class="w-full gap-1.5">
            <View class="flex-row items-center justify-end gap-1">
              <CarouselPrevious accessibilityLabel="builder-media-prev" class={`size-6 items-center justify-center border border-border/70 bg-card hover:bg-accent disabled:opacity-40 ${round("control")} ${FOCUS}`}><Glyph name="ChevronLeft" size={12} tone="neutral" /></CarouselPrevious>
              <CarouselNext accessibilityLabel="builder-media-next" class={`size-6 items-center justify-center border border-border/70 bg-card hover:bg-accent disabled:opacity-40 ${round("control")} ${FOCUS}`}><Glyph name="ChevronRight" size={12} tone="neutral" /></CarouselNext>
            </View>
            <CarouselContent accessibilityLabel="builder-media-list" class="flex-row gap-2">
              {mediaAssets().map((asset) => (
                <CarouselItem accessibilityLabel={asset.name} class="shrink-0">
                  <View accessibilityLabel={`builder-media-${asset.id}`} class={`w-44 max-w-full bg-background/40 gap-1.5 p-2 ${round("control")}`}>
                    {asset.thumb ? <Image src={asset.thumb} class={`h-20 w-full bg-muted/30 ${round("control")}`} style={{ objectFit: "cover" }} /> : <View class={`h-20 w-full items-center justify-center bg-muted/30 ${round("control")}`}><Glyph name={KIND_ICON[asset.kind]} size={18} color="muted-foreground" /></View>}
                    <Text class="line-clamp-1 text-xs font-medium text-foreground">{asset.name}</Text>
                    <View class="flex-row items-center justify-between gap-1"><Text class="text-xs tabular-nums text-muted-foreground">{fmtBytes(asset.size)}</Text><View class="flex-row items-center gap-0.5"><IconButton icon="Eye" label={`builder-media-open-${asset.id}`} hint={t("common.open")} size={GLYPH_SIZE.badge} onPress={() => openViewerAsset(asset.id)} /><IconButton icon="Trash2" label={`builder-media-remove-${asset.id}`} hint={t("common.delete")} size={GLYPH_SIZE.badge} onPress={() => removeMedia(projectId, asset.id)} /></View></View>
                  </View>
                </CarouselItem>
              ))}
            </CarouselContent>
          </Carousel>
        )}
        {mediaFailure() ? <ErrorBanner label="builder-media-error" text={mediaFailure()!} compact /> : null}
      </View>
    </View>
  );

  const tabText = (name: BuilderTabId): string => (name === "build" ? t("builder.tab.build") : t("builder.tab.media"));

  const headerIdentity = () => (
    <ToolbarGroup accessibilityLabel="builder-header-identity" class="min-w-0 flex-1 flex-row items-center gap-2">
      <View class="h-8 shrink-0 flex-col items-start justify-center">
        <StateBadge label="builder-run-state" state={headerStatus()} text={headerStatusText()} />
      </View>
      <Tip tip={<HintBox text={buildName()} wide />} class="min-w-0 flex-1">
        <Text class="line-clamp-1 min-w-0 text-xs font-medium text-foreground" accessibilityLabel="builder-build-name">{buildName()}</Text>
      </Tip>
    </ToolbarGroup>
  );

  const headerMode = () => (
    <ToolbarGroup accessibilityLabel="builder-mode-group" class={`${narrowHeader() ? "w-full justify-center" : "shrink-0"} flex-row items-center gap-1.5`}>
      <InfoHint label={t("builder.mode")} text={t("builder.settings.modeHint")} />
      <ToggleGroup axis="horizontal" class={`inline-flex flex-row items-center border border-border/80 bg-input/60 p-0.5 ${round("control")}`}>
        {(["clean-room", "deep"] as const).map((entry) => {
          const active = () => currentMode() === entry;
          return (
            <Toggle accessibilityLabel={`builder-mode ${entry}`} pressed={active()} onChange={() => mode.set({ ...mode(), [projectId]: entry })} class={`h-7 min-h-0 shrink-0 flex-row items-center justify-center px-2 text-xs font-medium ${round("chip")} ${FOCUS} ${DISABLED} ${active() ? "bg-primary/15 text-primary" : "text-muted-foreground hover:bg-accent/50 hover:text-foreground"}`}>
              <Text class={`whitespace-nowrap text-xs font-medium ${active() ? "text-primary" : "text-muted-foreground"}`}>{entry === "clean-room" ? t("builder.cleanRoom") : t("builder.deep")}</Text>
            </Toggle>
          );
        })}
      </ToggleGroup>
    </ToolbarGroup>
  );

  const headerActions = () => (
    <ToolbarGroup accessibilityLabel="builder-header-actions" class="shrink-0 flex-row items-center gap-1.5">
      {running() ? <ActionButton small icon="Square" label={t("common.cancel")} accessibilityLabel="builder-header-stop" onPress={stopBuild} /> : <ActionButton small primary icon="Hammer" label={t("builder.start")} accessibilityLabel="builder-header-start" disabled={backendState() !== "ready" || !request().trim()} onPress={() => startBuild(false)} />}
      <IconButton icon="Gauge" label="builder-quality-link" hint={t("ux.rebuild.metrics")} size={GLYPH_SIZE.section} boxClass="size-8" onPress={() => openPanel("task-quality")} />
      {props.wide !== true ? <IconButton icon="Maximize2" label="builder-open-workspace" hint={t("common.open")} size={GLYPH_SIZE.section} boxClass="size-8" onPress={() => openBuilderWorkspace()} /> : null}
    </ToolbarGroup>
  );

  return (
    <View class="min-h-0 flex-1" accessibilityLabel={props.wide === true ? "builder-workspace-body" : "panel-body-builder"}>
      <View class={`shrink-0 gap-2 border-b border-border/60 ${props.wide === true ? "px-4 py-2.5" : "px-3.5 py-2.5"}`} accessibilityLabel="builder-header">
        <Toolbar axis="horizontal" accessibilityLabel="builder-header-toolbar" class="flex-row flex-wrap items-center gap-2">
          {narrowHeader() ? (
            <>
              {headerIdentity()}
              {headerActions()}
              {headerMode()}
            </>
          ) : (
            <>
              {headerIdentity()}
              {headerMode()}
              <ToolbarSeparator class="mx-0.5 h-4 w-px shrink-0 self-center bg-border/80" />
              {headerActions()}
            </>
          )}
        </Toolbar>
        <Text class="text-xs leading-snug text-muted-foreground" accessibilityLabel="builder-subtitle">{t("ux.rebuild.builderSubtitle")}</Text>
      </View>

      <Tabs orientation="horizontal" indicatorClass="bottom-0 h-0.5 rounded-full bg-primary" class="mx-3.5 mt-2 shrink-0 flex-row flex-nowrap gap-1 border-b border-border/50" accessibilityLabel="builder-tabs">
        {TABS.map((name) => (
          <Tab accessibilityLabel={`builder-tab ${name}`} selected={tab() === name} onPress={() => tab.set(name)} class={`min-w-0 flex-1 items-center px-1.5 py-1.5 hover:bg-accent/60 active:bg-accent ${FOCUS} ${DISABLED} ${round("control")}`}>
            <Text class={tab() === name ? "line-clamp-1 text-xs font-medium text-foreground" : "line-clamp-1 text-xs text-muted-foreground"}>{tabText(name)}</Text>
          </Tab>
        ))}
      </Tabs>

      {panelErrorText() !== "" ? (
        <View class="shrink-0 px-3.5 pt-2">
          <ErrorBanner label="builder-start-error" text={panelErrorText()} compact />
        </View>
      ) : null}

      <Scroll class="min-h-0 flex-1 overflow-hidden" contentClass={props.wide === true ? "gap-4 px-4 py-4" : "gap-4 px-3.5 py-3.5"}>
        <View class={props.wide === true ? "mx-auto w-full min-w-0 max-w-5xl gap-4" : "min-w-0 gap-4"}>
          {isRateLimitedOrQuota() ? <TonePanel tone="warning" icon="TriangleAlert" label="builder-limit-banner" title={headerStatusText()} action={running() ? <ActionButton small icon="Square" label={t("common.cancel")} accessibilityLabel="builder-limit-stop" onPress={stopBuild} /> : undefined}>{runErrorText() ? <Text class="text-xs text-foreground">{runErrorText()}</Text> : undefined}</TonePanel> : null}
          {tab() === "build" ? buildTab() : mediaSection()}
        </View>
      </Scroll>

      <View class="shrink-0 flex-row items-center gap-1.5 border-t border-border/60 px-3.5 py-2">
        <ActionToolbar accessibilityLabel="builder-footer-actions"><ActionToolbarGroup class="flex-row items-center gap-1"><IconButton icon="RefreshCw" label="builder-panel-refresh" hint={t("common.refresh", "refreshAction")} size={GLYPH_SIZE.section} onPress={refreshState} /></ActionToolbarGroup></ActionToolbar>
        <View class="flex-1" /><Text class="text-xs text-muted-foreground">{running() ? t("trace.running") : t("builder.idle")}</Text>
      </View>
    </View>
  );
}

export function Builder() {
  return <BuilderView />;
}
