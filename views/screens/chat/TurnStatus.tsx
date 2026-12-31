import { effect, signal, Text, token, View, type Signal } from "nsh";
import { Button, Collapsible, Progress } from "nsh/base";
import { activeTool, canContinue, continueTurn, currentTask, isTurning, pendingApproval, pendingRefusal, questionItems, taskActivity, taskOutcome, taskTurnContext, type ChatActivity } from "../../chat";
import { GLYPH_SIZE, Glyph, stateMark, type GlyphTone } from "../../glyph";
import type { IconName } from "../../icons";
import { planFor, type PlanProgress } from "../../plan-progress";
import { fmtUsd } from "../../format";
import { t } from "../../store";
import { clip, DISABLED, fill, FOCUS, HintBox, round, Tip } from "../../ui/kit";

/** The state a person sees: a task with a turn in flight is running even before the row says so; a terminal outcome wins over a stale running snapshot row. */
export const shownState = (): string => {
  const task = currentTask();
  if (task === null) return "";
  const outcome = taskOutcome(task.id);
  if (task.state === "running" && outcome !== null) {
    return outcome === "completed" ? "done" : outcome;
  }
  return isTurning(task.id) ? "running" : task.state;
};

export function stateText(state: string): string {
  const key = `state.${state === "awaiting-user" ? "awaiting" : state}`;
  const text = t(key);
  return text === key ? state : text;
}

const compactNumber = (n: number): string =>
  n >= 1_000_000 ? `${Number((n / 1_000_000).toFixed(1))}M` : n >= 1000 ? `${Math.round(n / 1000)}k` : String(n);

export type ContextSeverity = "success" | "warning" | "orange" | "destructive";

/** Context window usage severity: <50 success, 50-69 warning, 70-84 orange, >=85 destructive. */
export function contextSeverity(pct: number): ContextSeverity {
  const clamped = Number.isFinite(pct) ? Math.min(100, Math.max(0, pct)) : 0;
  if (clamped >= 85) return "destructive";
  if (clamped >= 70) return "orange";
  if (clamped >= 50) return "warning";
  return "success";
}

/** Threshold color for the context meter; orange is mixed from the warning and destructive tokens. */
export function contextSeverityColor(pct: number): string {
  const severity = contextSeverity(pct);
  if (severity === "orange") return `color-mix(in srgb, ${token("warning")} 50%, ${token("destructive")} 50%)`;
  return token(severity);
}

/** Compact activity strip text and tool name: one NSH-clamped line inside the composer column. */
export const turnStripTextClass = "min-w-0 flex-1 line-clamp-1 text-xs font-medium text-foreground";
export const turnStripToolClass = "min-w-0 shrink line-clamp-1 max-w-40 font-mono text-xs text-muted-foreground";
/** Expanded turn activity text and tool name: shrink and clamp instead of nowrap overflow. */
export const turnActivityTextClass = "min-w-0 shrink line-clamp-1 text-xs font-semibold text-foreground";
export const turnActivityToolClass = "min-w-0 max-w-24 shrink line-clamp-1 font-mono text-xs text-muted-foreground";

const CARD_PADDING = "px-2.5 py-2";
const CARD_ROW = "min-w-0 flex-1 flex-row items-center gap-2.5";
const CARD_BODY = "min-w-0 flex-1 flex-col gap-0.5";
const CARD_LABEL = "min-w-0 line-clamp-1 text-xs uppercase tracking-wide text-muted-foreground";
const CARD_VALUE = "min-w-0 flex-row items-center gap-1.5";
const CARD_TILE = "size-7 shrink-0 items-center justify-center";

interface TurnSnapshot {
  id: () => string;
  text: () => string;
  mark: () => { icon: IconName; tone: GlyphTone };
  tool: () => ReturnType<typeof activeTool>;
  progress: () => PlanProgress;
  hasContext: () => boolean;
  contextPct: () => number;
  pctText: () => string;
  contextTokens: () => number;
  cachedTokens: () => number;
  costText: () => string;
  maxContext: () => number;
  compacting: () => boolean;
  canResume: () => boolean;
  contextTip: () => string;
  planTip: () => string;
}

const MAX_SUFFIX_MIN_WIDTH = 600;

function CompactStrip(props: { turn: TurnSnapshot; expanded: Signal<boolean> }) {
  const { turn, expanded } = props;
  const stripWidth = signal(0);
  const showsMax = (): boolean => stripWidth() === 0 || stripWidth() >= MAX_SUFFIX_MIN_WIDTH;
  const severityColor = (): string => contextSeverityColor(turn.contextPct());
  const divider = (name: string) => (
    <View class="w-px self-stretch shrink-0 bg-border/60" accessibilityLabel={`turn-strip-separator ${name}`} />
  );
  const contextLabel = (): string =>
    `turn-context-strip ${turn.pctText()}${turn.compacting() ? ` ${t("task.compacting")}` : ""} ${t("task.cost")} ${turn.costText()}`;
  return (
    <View
      class={`w-full min-w-0 flex-row items-center gap-2 border border-border bg-card/60 px-3 py-1.5 ${round("card")}`}
      onLayout={(event) => stripWidth.set(Math.round(event.bounds.size.width))}
    >
      <Glyph name={turn.mark().icon} size={12} tone={turn.mark().tone} />
      <Text class={turnStripTextClass} accessibilityLabel="turn-text">
        {turn.text()}
      </Text>
      {turn.tool() !== null ? (
        <Text class={turnStripToolClass}>{turn.tool()!.name}</Text>
      ) : null}
      {turn.progress().total > 0 ? (
        <>
          {divider("plan")}
          <Tip tip={<HintBox text={turn.planTip()} wide />}>
            <View
              class="min-w-0 shrink flex-row items-center gap-1.5"
              accessibilityLabel={`${t("task.progress")} ${turn.progress().done}/${turn.progress().total}`}
            >
              <View class="w-12 shrink-0">
                <Progress
                  accessibilityLabel="turn-plan-progress"
                  value={turn.progress().pct}
                  trackClass="h-1.5 rounded-full bg-muted"
                  indicatorClass="h-1.5 rounded-full bg-success"
                />
              </View>
              <Text class="min-w-0 shrink line-clamp-1 font-mono text-xs text-muted-foreground">
                {`${turn.progress().done}/${turn.progress().total}`}
              </Text>
            </View>
          </Tip>
        </>
      ) : null}
      {turn.hasContext() ? (
        <>
          {divider("context")}
          <Tip tip={<HintBox text={turn.contextTip()} wide />}>
            <View class="min-w-0 shrink flex-row items-center gap-1.5" accessibilityLabel={contextLabel()}>
              <View class="w-12 shrink-0">
                <Progress
                  accessibilityLabel="turn-context-progress"
                  value={turn.contextPct()}
                  trackClass="h-1.5 rounded-full bg-muted"
                  indicatorClass="h-1.5 rounded-full"
                  indicatorStyle={{ backgroundColor: severityColor() }}
                />
              </View>
              <Text class="shrink-0 line-clamp-1 font-mono text-xs" style={{ color: severityColor() }}>
                {turn.pctText()}
              </Text>
              {showsMax() && turn.maxContext() > 0 ? (
                <Text class="min-w-0 shrink truncate font-mono text-xs text-muted-foreground">
                  {`/ ${compactNumber(turn.maxContext())}`}
                </Text>
              ) : null}
            </View>
          </Tip>
        </>
      ) : null}
      {divider("actions")}
      <View class="shrink-0 flex-row items-center gap-1" accessibilityLabel="turn-strip-actions">
        {turn.canResume() ? (
          <Button
            accessibilityLabel="turn-continue"
            onPress={() => continueTurn(turn.id())}
            class={`h-6 shrink-0 flex-row items-center gap-1 px-2 hover:bg-accent active:bg-accent/80 ${round("control")} ${FOCUS} ${DISABLED}`}
          >
            <Glyph name="Play" size={GLYPH_SIZE.badge} tone="primary" />
            <Text class="text-xs text-foreground">{t("task.continue")}</Text>
          </Button>
        ) : null}
        <Tip tip={<HintBox text={t("task.expandStatus")} />}>
          <Button
            accessibilityLabel={t("task.expandStatus")}
            expanded={false}
            onPress={() => expanded.set(true)}
            class={`size-7 shrink-0 items-center justify-center hover:bg-accent active:bg-accent/80 ${round("control")} ${FOCUS} ${DISABLED}`}
          >
            <Glyph name="ChevronsUp" size={13} tone="neutral" />
          </Button>
        </Tip>
      </View>
    </View>
  );
}

function ExpandedPanel(props: { turn: TurnSnapshot; expanded: Signal<boolean>; activityOpen: Signal<boolean> }) {
  const { turn, expanded, activityOpen } = props;
  const hasToolDetail = (): boolean => turn.tool() !== null && turn.tool()!.summary.trim() !== "";
  const severityColor = (): string => contextSeverityColor(turn.contextPct());
  const collapse = (): void => {
    activityOpen.set(false);
    expanded.set(false);
  };
  effect(() => {
    if (!hasToolDetail()) activityOpen.set(false);
  });
  const progressCurrent = (): string => {
    const plan = turn.progress();
    if (plan.current === undefined) return "";
    return [plan.currentSection, plan.current].filter((part) => part !== undefined && part !== "").join(" · ");
  };
  const progressLabel = (): string => {
    const plan = turn.progress();
    if (plan.total === 0) return `${t("task.progress")} ${t("task.noPlan")}`;
    const base = `${t("task.progress")} ${plan.done}/${plan.total} (${plan.pct}%)`;
    const current = progressCurrent();
    return current === "" ? base : `${base} · ${current}`;
  };
  return (
    <View class="w-full min-w-0 gap-1.5">
      <View class={`w-full min-w-0 flex-row items-stretch overflow-hidden border border-border bg-card/60 ${round("card")}`}>
        {turn.hasContext() ? (
          <View
            class="min-w-0 flex-1 border-r border-border/60"
            accessibilityLabel={`turn-context-card ${turn.pctText()}${turn.compacting() ? ` ${t("task.compacting")}` : ""} ${t("task.cost")} ${turn.costText()}`}
          >
            <Tip tip={<HintBox text={turn.contextTip()} wide />} class="min-w-0 flex-1">
              <View
                focusable
                class={`${CARD_ROW} ${CARD_PADDING} ${round("control")} ${FOCUS}`}
                accessibilityLabel="turn-context-card-body"
              >
                <View testID="turn-context-icon" class={`${CARD_TILE} ${round("control")}`} style={{ backgroundColor: `color-mix(in srgb, ${token("success")} 14%, transparent)` }}>
                  <Glyph name="Database" size={14} tone="success" />
                </View>
                <View class={CARD_BODY}>
                  <Text testID="turn-context-label" class={CARD_LABEL}>{t("task.context")}</Text>
                  <View testID="turn-context-value" class={CARD_VALUE}>
                    <Text class="shrink-0 line-clamp-1 font-mono text-xs font-semibold" style={{ color: severityColor() }}>
                      {turn.pctText()}
                    </Text>
                    {turn.maxContext() > 0 ? (
                      <Text class="min-w-0 shrink line-clamp-1 font-mono text-xs text-muted-foreground">{`/ ${compactNumber(turn.maxContext())}`}</Text>
                    ) : null}
                    <View class="ms-auto shrink-0 flex-row items-center gap-1">
                      {turn.compacting() ? (
                        <Text class="min-w-0 shrink line-clamp-1 text-xs font-semibold" style={{ color: token("warning") }}>
                          {t("task.compacting")}
                        </Text>
                      ) : turn.maxContext() > 0 ? (
                        <View class="w-12 shrink-0">
                          <Progress
                            accessibilityLabel="turn-context-progress"
                            value={turn.contextPct()}
                            trackClass="h-1.5 rounded-full bg-muted"
                            indicatorClass="h-1.5 rounded-full"
                            indicatorStyle={{ backgroundColor: severityColor() }}
                          />
                        </View>
                      ) : null}
                    </View>
                  </View>
                </View>
              </View>
            </Tip>
          </View>
        ) : null}

        <View class="min-w-0 flex-1 border-r border-border/60" accessibilityLabel="turn-progress-card">
          <Tip
            tip={turn.progress().total > 0 ? <HintBox text={turn.planTip()} wide /> : undefined}
            class="min-w-0 flex-1"
          >
            <View
              focusable
              class={`${CARD_ROW} ${CARD_PADDING} ${round("control")} ${FOCUS}`}
              accessibilityLabel={progressLabel()}
            >
              <View testID="turn-progress-icon" class={`${CARD_TILE} ${round("control")}`} style={{ backgroundColor: `color-mix(in srgb, ${token("success")} 14%, transparent)` }}>
                <Glyph name="ListChecks" size={14} tone="success" />
              </View>
              <View class={CARD_BODY}>
                <Text testID="turn-progress-label" class={CARD_LABEL}>{t("task.progress")}</Text>
                {turn.progress().total > 0 ? (
                  <View testID="turn-progress-value" class={CARD_VALUE}>
                    <View class="w-14 shrink-0">
                      <Progress
                        accessibilityLabel="turn-plan-progress"
                        value={turn.progress().pct}
                        trackClass="h-1.5 rounded-full bg-muted"
                        indicatorClass="h-1.5 rounded-full bg-success"
                      />
                    </View>
                    <Text class="shrink-0 line-clamp-1 font-mono text-xs font-semibold text-foreground">{`${turn.progress().pct}%`}</Text>
                    <Text class="min-w-0 shrink line-clamp-1 font-mono text-xs text-muted-foreground">{`${turn.progress().done}/${turn.progress().total}`}</Text>
                  </View>
                ) : (
                  <View testID="turn-progress-value" class="min-w-0 flex-row items-center">
                    <Text class="min-w-0 flex-1 line-clamp-1 text-xs text-muted-foreground">{t("task.noPlan")}</Text>
                  </View>
                )}
              </View>
            </View>
          </Tip>
        </View>

        <View class={`min-w-0 flex-1 flex-row items-center gap-1 ${CARD_PADDING}`} accessibilityLabel="turn-activity-card">
          {hasToolDetail() ? (
            <Button
              accessibilityLabel="turn-activity-toggle"
              expanded={activityOpen()}
              onPress={() => activityOpen.set(!activityOpen())}
              class={`${CARD_ROW} text-start hover:bg-accent active:bg-accent/80 ${round("control")} ${FOCUS} ${DISABLED}`}
            >
              <View testID="turn-activity-icon" class={`${CARD_TILE} bg-background/50 ${round("control")}`}>
                <Glyph name={turn.mark().icon} size={GLYPH_SIZE.action} tone={turn.mark().tone} />
              </View>
              <View class={CARD_BODY}>
                <Text testID="turn-activity-label" class={CARD_LABEL}>{t("task.turn")}</Text>
                <View testID="turn-activity-value" class={CARD_VALUE}>
                  <Text class={turnActivityTextClass} accessibilityLabel="turn-text">
                    {turn.text()}
                  </Text>
                  <Text class={turnActivityToolClass}>{turn.tool()!.name}</Text>
                </View>
              </View>
              <Glyph name={activityOpen() ? "ChevronUp" : "ChevronDown"} size={12} tone="neutral" />
            </Button>
          ) : (
            <View class={CARD_ROW}>
              <View testID="turn-activity-icon" class={`${CARD_TILE} bg-background/50 ${round("control")}`}>
                <Glyph name={turn.mark().icon} size={GLYPH_SIZE.action} tone={turn.mark().tone} />
              </View>
              <View class={CARD_BODY}>
                <Text testID="turn-activity-label" class={CARD_LABEL}>{t("task.turn")}</Text>
                <View testID="turn-activity-value" class={CARD_VALUE}>
                  <Text class={turnActivityTextClass} accessibilityLabel="turn-text">
                    {turn.text()}
                  </Text>
                  {turn.tool() !== null ? (
                    <Text class={turnActivityToolClass}>{turn.tool()!.name}</Text>
                  ) : null}
                </View>
              </View>
            </View>
          )}
          {turn.canResume() ? (
            <Button
              accessibilityLabel="turn-continue"
              onPress={() => continueTurn(turn.id())}
              class={`h-7 shrink-0 flex-row items-center gap-1 px-2 hover:bg-accent active:bg-accent/80 ${round("control")} ${FOCUS} ${DISABLED}`}
            >
              <Glyph name="Play" size={12} tone="primary" />
              <Text class="text-xs text-foreground">{t("task.continue")}</Text>
            </Button>
          ) : null}
          <Tip tip={<HintBox text={t("task.collapseStatus")} />}>
            <Button
              accessibilityLabel={t("task.collapseStatus")}
              expanded
              onPress={collapse}
              class={`size-7 shrink-0 items-center justify-center hover:bg-accent active:bg-accent/80 ${round("control")} ${FOCUS} ${DISABLED}`}
            >
              <Glyph name="ChevronsDown" size={13} tone="neutral" />
            </Button>
          </Tip>
        </View>
      </View>

      {hasToolDetail() && activityOpen() ? (
        <Collapsible
          open
          content={
            <View class={`border border-border bg-background p-2 ${round("control")}`} accessibilityLabel="turn-activity-detail">
              <Text class="mb-1 text-xs font-semibold text-muted-foreground">{turn.tool()!.name}</Text>
              <Text class="font-mono text-xs text-foreground">{turn.tool()!.summary}</Text>
            </View>
          }
        />
      ) : null}
    </View>
  );
}

/**
 * The state of the turn at the head of the composer: compact 1-line strip by default with a
 * reactive expand/collapse toggle revealing Context window, Plan progress, and active tool detail.
 */
export function TurnStatus() {
  const expanded = signal(false);
  const activityOpen = signal(false);
  const id = () => currentTask()?.id ?? "";
  const state = () => shownState();
  const turning = () => isTurning(id());
  const waiting = () =>
    pendingApproval()?.decision === null ||
    pendingRefusal()?.decision === null ||
    questionItems(id()).some((item) => item.answered === undefined);
  const tool = () => activeTool(id());
  const activity = () => taskActivity(id());
  const context = () => taskTurnContext(id());
  const progress = () => planFor(id());
  const canResume = () => id() !== "" && !turning() && canContinue(state());
  const activityText = (current: ChatActivity): string => {
    if (current.phase === "runningTool") {
      return current.tool !== undefined && current.tool !== ""
        ? fill(t("chat.activity.runningToolNamed"), { tool: current.tool })
        : t("chat.activity.runningTool");
    }
    return t(`chat.activity.${current.phase}`);
  };
  const running = (): boolean => taskOutcome(id()) === null && (activity() !== null || tool() !== null || turning());

  const contextTokens = () => context()?.contextTokens ?? context()?.tokensIn ?? 0;
  const cachedTokens = () => context()?.cacheTokens ?? 0;
  const maxContext = () => context()?.maxContextTokens ?? 0;
  const contextPct = () => (maxContext() > 0 ? Math.min(100, Math.round((contextTokens() / maxContext()) * 100)) : 0);
  const pctText = () => (contextTokens() > 0 ? `${contextPct()}%` : "—");
  const costText = (): string => {
    const ctx = context();
    if (ctx === null) return t("task.costUnknown");
    if (ctx.costKnown === true) return fmtUsd(ctx.costUsd ?? 0);
    if (ctx.costKnown === false) return t("task.costUnknown");
    return typeof ctx.costUsd === "number" && ctx.costUsd > 0 ? fmtUsd(ctx.costUsd) : t("task.costUnknown");
  };
  const hasContext = (): boolean => {
    const ctx = context();
    if (ctx === null) return false;
    return (
      maxContext() > 0 ||
      contextTokens() > 0 ||
      cachedTokens() > 0 ||
      ctx.tokensIn > 0 ||
      ctx.compacting === true ||
      ctx.costUsd !== undefined ||
      ctx.costKnown !== undefined
    );
  };

  const text = (): string =>
    waiting()
      ? t("chat.turn.waiting")
      : activity() !== null
        ? activityText(activity()!)
        : running()
          ? t("chat.turn.running")
          : stateText(state());

  const mark = (): { icon: IconName; tone: GlyphTone } =>
    waiting()
      ? { icon: "ShieldAlert", tone: "warning" }
      : activity() !== null || running()
        ? { icon: "Loader2", tone: "primary" }
        : stateMark(state());

  const contextTip = (): string => {
    const ctx = context();
    if (ctx === null) return "";
    const parts = [
      `${t("turn.window")}: ${maxContext() > 0 ? compactNumber(maxContext()) : "—"}`,
      `${t("turn.lastCall")}: ${contextTokens() > 0 ? compactNumber(contextTokens()) : "—"}`,
    ];
    if (cachedTokens() > 0) parts.push(`${t("turn.cachedCumulative")}: ${compactNumber(cachedTokens())}`);
    parts.push(`${t("task.cost")}: ${costText()}`);
    if (ctx.compacting === true) parts.push(t("task.compacting"));
    else if (contextTokens() > 0 && maxContext() > 0) parts.push(fill(t("turn.ofWindow"), { n: contextPct() }));
    return parts.join("\n");
  };

  const planTip = (): string => {
    const plan = progress();
    if (plan.total === 0) return "";
    const lines = [
      `${t("task.progress")} ${plan.done}/${plan.total} (${plan.pct}%)`,
      ...(plan.current === undefined ? [] : [`${t("task.planCurrentSection")}: ${plan.currentSection ?? ""} · ${plan.current}`]),
      ...plan.sections.map((section) => `${section.title}: ${section.done}/${section.total} (${section.pct}%)`),
    ];
    return clip(lines.join("\n"), 600);
  };

  const turn: TurnSnapshot = {
    id,
    text,
    mark,
    tool,
    progress,
    hasContext,
    contextPct,
    pctText,
    contextTokens,
    cachedTokens,
    costText,
    maxContext,
    compacting: () => context()?.compacting === true,
    canResume,
    contextTip,
    planTip,
  };

  return (
    <View class="w-full min-w-0 shrink-0" accessibilityLabel="turn-status">
      {expanded() ? (
        <ExpandedPanel turn={turn} expanded={expanded} activityOpen={activityOpen} />
      ) : (
        <CompactStrip turn={turn} expanded={expanded} />
      )}
    </View>
  );
}
