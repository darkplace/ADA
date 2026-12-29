import { signal, Text, token, View, type Signal } from "nsh";
import { Button, Collapsible, Progress } from "nsh/base";
import { activeTool, canContinue, continueTurn, currentTask, isTurning, pendingApproval, pendingRefusal, taskTurnContext } from "../../chat";
import { GLYPH_SIZE, Glyph, stateMark, type GlyphTone } from "../../glyph";
import type { IconName } from "../../icons";
import { planFor, type PlanProgress } from "../../plan-progress";
import { t } from "../../store";
import { clip, DISABLED, fill, FOCUS, HintBox, round, Tip } from "../../ui/kit";

/** The state a person sees: a task with a turn in flight is running even before the row says so. */
export const shownState = (): string =>
  currentTask() !== null && isTurning(currentTask()?.id ?? "") ? "running" : (currentTask()?.state ?? "");

export function stateText(state: string): string {
  const key = `state.${state === "awaiting-user" ? "awaiting" : state}`;
  const text = t(key);
  return text === key ? state : text;
}

const compactNumber = (n: number): string =>
  n >= 1_000_000 ? `${Number((n / 1_000_000).toFixed(1))}M` : n >= 1000 ? `${Math.round(n / 1000)}k` : String(n);

interface TurnSnapshot {
  id: () => string;
  text: () => string;
  mark: () => { icon: IconName; tone: GlyphTone };
  tool: () => ReturnType<typeof activeTool>;
  progress: () => PlanProgress;
  hasContext: () => boolean;
  contextPct: () => number;
  maxContext: () => number;
  compacting: () => boolean;
  canResume: () => boolean;
  contextTip: () => string;
  planTip: () => string;
}

function CompactStrip(props: { turn: TurnSnapshot; expanded: Signal<boolean> }) {
  const { turn, expanded } = props;
  return (
    <View class={`flex-row items-center gap-2 border border-border bg-card/60 px-3 py-1.5 ${round("card")}`}>
      <Glyph name={turn.mark().icon} size={12} tone={turn.mark().tone} />
      <Text class="min-w-0 flex-1 truncate text-xs font-medium text-foreground" accessibilityLabel="turn-text">
        {turn.text()}
      </Text>
      {turn.tool() !== null ? (
        <Text class="max-w-40 truncate font-mono text-xs text-muted-foreground">{turn.tool()!.name}</Text>
      ) : null}
      {turn.progress().total > 0 ? (
        <Tip tip={<HintBox text={turn.planTip()} wide />}>
          <View
            class="shrink-0 flex-row items-center gap-1.5"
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
            <Text class="shrink-0 font-mono text-xs text-muted-foreground">
              {`${turn.progress().done}/${turn.progress().total}`}
            </Text>
          </View>
        </Tip>
      ) : null}
      {turn.hasContext() ? (
        <Tip tip={<HintBox text={turn.contextTip()} wide />}>
          <Text class="shrink-0 font-mono text-xs" style={{ color: token("success") }}>
            {`${turn.contextPct()}%`}
          </Text>
        </Tip>
      ) : null}
      {turn.canResume() ? (
        <Button
          accessibilityLabel="turn-continue"
          onPress={() => continueTurn(turn.id())}
          class={`h-6 shrink-0 flex-row items-center gap-1 px-2 hover:bg-accent ${round("control")} ${FOCUS} ${DISABLED}`}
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
          class={`size-7 shrink-0 items-center justify-center hover:bg-accent active:bg-accent/80 ${round("control")} ${FOCUS}`}
        >
          <Glyph name="ChevronsUp" size={13} tone="neutral" />
        </Button>
      </Tip>
    </View>
  );
}

function ExpandedPanel(props: { turn: TurnSnapshot; expanded: Signal<boolean>; activityOpen: Signal<boolean> }) {
  const { turn, expanded, activityOpen } = props;
  const hasToolDetail = (): boolean => turn.tool() !== null && turn.tool()!.summary.trim() !== "";
  const collapse = (): void => {
    activityOpen.set(false);
    expanded.set(false);
  };
  return (
    <View class="gap-1.5">
      <View class={`flex-row flex-wrap items-stretch overflow-hidden border border-border bg-card/60 ${round("card")}`}>
        {turn.hasContext() ? (
          <View class="min-w-0 border-r border-border/60" style={{ flexGrow: 1, flexShrink: 1, flexBasis: 160, minWidth: 0, maxWidth: "100%" }} accessibilityLabel="turn-context-card">
            <Tip tip={<HintBox text={turn.contextTip()} wide />} class="flex-1">
              <View class="flex-row items-center gap-2.5 px-2.5 py-2">
                <View class={`size-7 shrink-0 items-center justify-center ${round("control")}`} style={{ backgroundColor: `color-mix(in srgb, ${token("success")} 14%, transparent)` }}>
                  <Glyph name="Database" size={14} tone="success" />
                </View>
                <View class="min-w-0 flex-1 gap-0.5">
                  <Text class="text-xs uppercase tracking-wide text-muted-foreground">{t("task.context")}</Text>
                  <View class="flex-row items-center gap-1.5">
                    <Text class="shrink-0 font-mono text-xs font-semibold" style={{ color: token("success") }}>
                      {`${turn.contextPct()}%`}
                    </Text>
                    {turn.maxContext() > 0 ? (
                      <Text class="shrink-0 font-mono text-xs text-muted-foreground">{`/ ${compactNumber(turn.maxContext())}`}</Text>
                    ) : null}
                    <View class="ms-auto flex-row items-center gap-1">
                      {turn.compacting() ? (
                        <Text class="text-xs font-semibold" style={{ color: token("warning") }}>
                          {t("task.compacting")}
                        </Text>
                      ) : turn.maxContext() > 0 ? (
                        <View class="w-12">
                          <Progress
                            accessibilityLabel="turn-context-progress"
                            value={turn.contextPct()}
                            trackClass="h-1.5 rounded-full bg-muted"
                            indicatorClass="h-1.5 rounded-full bg-success"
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

        <View class="min-w-0 border-r border-border/60" style={{ flexGrow: 1, flexShrink: 1, flexBasis: 160, minWidth: 0, maxWidth: "100%" }} accessibilityLabel="turn-progress-card">
          {turn.progress().total > 0 ? (
            <View class="flex-col">
              <Tip tip={<HintBox text={turn.planTip()} wide />}>
                <View class="flex-row items-center gap-2.5 px-2.5 py-2" accessibilityLabel={`${t("task.progress")} ${turn.progress().done}/${turn.progress().total}`}>
                  <View class={`size-7 shrink-0 items-center justify-center ${round("control")}`} style={{ backgroundColor: `color-mix(in srgb, ${token("success")} 15%, transparent)` }}>
                    <Glyph name="ListChecks" size={14} tone="success" />
                  </View>
                  <View class="min-w-0 flex-1 gap-0.5">
                    <Text class="text-xs uppercase tracking-wide text-muted-foreground">{t("task.progress")}</Text>
                    <View class="flex-row flex-wrap items-center gap-1.5">
                      <View class="w-14 shrink-0">
                        <Progress
                          accessibilityLabel="turn-plan-progress"
                          value={turn.progress().pct}
                          trackClass="h-1.5 rounded-full bg-muted"
                          indicatorClass="h-1.5 rounded-full bg-success"
                        />
                      </View>
                      <Text class="shrink-0 font-mono text-xs font-semibold text-foreground">{`${turn.progress().pct}%`}</Text>
                      <Text class="shrink-0 font-mono text-xs text-muted-foreground">{`${turn.progress().done}/${turn.progress().total}`}</Text>
                    </View>
                    {turn.progress().current ? (
                      <Text class="min-w-0 truncate text-xs text-muted-foreground" accessibilityLabel="turn-plan-current">
                        {`${turn.progress().currentSection ?? ""} · ${turn.progress().current}`}
                      </Text>
                    ) : null}
                  </View>
                </View>
              </Tip>
              {turn.progress().sections.length === 0 ? null : (
                <View class="gap-1 border-t border-border/50 px-2.5 py-1.5" accessibilityLabel="turn-plan-sections">
                  {turn.progress().sections.map((section, index) => (
                    <View class="min-w-0 flex-row flex-wrap items-center gap-x-1.5 gap-y-0.5" accessibilityLabel={`turn-plan-section ${index + 1}`}>
                      <Text class="min-w-0 flex-1 truncate text-xs text-muted-foreground">{section.title}</Text>
                      <View class="w-12 shrink-0">
                        <Progress
                          accessibilityLabel={`turn-plan-section-progress ${index + 1}`}
                          value={section.pct}
                          trackClass="h-1 rounded-full bg-muted"
                          indicatorClass="h-1 rounded-full bg-success"
                        />
                      </View>
                      <Text class="shrink-0 font-mono text-xs text-muted-foreground">{`${section.done}/${section.total}`}</Text>
                    </View>
                  ))}
                </View>
              )}
            </View>
          ) : (
            <View class="flex-row items-center gap-2.5 px-2.5 py-2">
              <View class={`size-7 shrink-0 items-center justify-center ${round("control")}`} style={{ backgroundColor: `color-mix(in srgb, ${token("success")} 15%, transparent)` }}>
                <Glyph name="ListChecks" size={14} tone="success" />
              </View>
              <View class="min-w-0 flex-1 gap-0.5">
                <Text class="text-xs uppercase tracking-wide text-muted-foreground">{t("task.progress")}</Text>
                <Text class="text-xs text-muted-foreground">{t("task.noPlan")}</Text>
              </View>
            </View>
          )}
        </View>

        <View class="min-w-0 flex-row items-center gap-1 px-2.5 py-2" style={{ flexGrow: 1, flexShrink: 1, flexBasis: 192, minWidth: 0, maxWidth: "100%" }}>
          {hasToolDetail() ? (
            <Button
              accessibilityLabel="turn-activity-toggle"
              expanded={activityOpen()}
              onPress={() => activityOpen.set(!activityOpen())}
              class={`min-w-0 flex-1 flex-row items-center gap-2 px-1 py-0.5 text-start hover:bg-accent/50 active:bg-accent/80 ${round("control")} ${FOCUS}`}
            >
              <View class={`size-7 shrink-0 items-center justify-center bg-background/50 ${round("control")}`}>
                <Glyph name={turn.mark().icon} size={GLYPH_SIZE.action} tone={turn.mark().tone} />
              </View>
              <View class="min-w-0 flex-1 gap-0.5">
                <Text class="text-xs uppercase tracking-wide text-muted-foreground">{t("task.turn")}</Text>
                <View class="flex-row items-center gap-1.5">
                  <Text class="truncate text-xs font-semibold text-foreground" accessibilityLabel="turn-text">
                    {turn.text()}
                  </Text>
                  <Text class="truncate font-mono text-xs text-muted-foreground">{turn.tool()!.name}</Text>
                </View>
              </View>
              <Glyph name={activityOpen() ? "ChevronUp" : "ChevronDown"} size={12} tone="neutral" />
            </Button>
          ) : (
            <View class="min-w-0 flex-1 flex-row items-center gap-2">
              <View class={`size-7 shrink-0 items-center justify-center bg-background/50 ${round("control")}`}>
                <Glyph name={turn.mark().icon} size={GLYPH_SIZE.action} tone={turn.mark().tone} />
              </View>
              <View class="min-w-0 flex-1 gap-0.5">
                <Text class="text-xs uppercase tracking-wide text-muted-foreground">{t("task.turn")}</Text>
                <View class="flex-row items-center gap-1.5">
                  <Text class="truncate text-xs font-semibold text-foreground" accessibilityLabel="turn-text">
                    {turn.text()}
                  </Text>
                  {turn.tool() !== null ? (
                    <Text class="truncate font-mono text-xs text-muted-foreground">{turn.tool()!.name}</Text>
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
              class={`size-7 shrink-0 items-center justify-center hover:bg-accent active:bg-accent/80 ${round("control")} ${FOCUS}`}
            >
              <Glyph name="ChevronsDown" size={13} tone="neutral" />
            </Button>
          </Tip>
        </View>
      </View>

      {hasToolDetail() ? (
        <Collapsible
          open={activityOpen()}
          reveal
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
  const waiting = () => pendingApproval()?.decision === null || pendingRefusal()?.decision === null;
  const tool = () => activeTool(id());
  const context = () => taskTurnContext(id());
  const progress = () => planFor(id());
  const canResume = () => id() !== "" && !turning() && canContinue(state());

  const contextTokens = () => context()?.contextTokens ?? context()?.tokensIn ?? 0;
  const maxContext = () => context()?.maxContextTokens ?? 0;
  const contextPct = () => (maxContext() > 0 ? Math.min(100, Math.round((contextTokens() / maxContext()) * 100)) : 0);
  const hasContext = () => context() !== null && (contextTokens() > 0 || context()?.compacting === true);

  const text = (): string =>
    waiting()
      ? t("chat.turn.waiting")
      : tool() !== null || turning()
        ? t("chat.turn.running")
        : stateText(state());

  const mark = (): { icon: IconName; tone: GlyphTone } =>
    waiting()
      ? { icon: "ShieldAlert", tone: "warning" }
      : tool() !== null || turning()
        ? { icon: "Loader2", tone: "primary" }
        : stateMark(state());

  const contextTip = (): string => {
    const ctx = context();
    if (ctx === null) return "";
    const parts = [
      `${t("turn.window")}: ${maxContext() > 0 ? compactNumber(maxContext()) : "—"}`,
      `${t("turn.lastCall")}: ${contextTokens() > 0 ? compactNumber(contextTokens()) : "—"}`,
    ];
    if ((ctx.cacheTokens ?? 0) > 0) parts.push(`${t("turn.cached")}: ${compactNumber(ctx.cacheTokens)}`);
    parts.push(ctx.compacting === true ? t("task.compacting") : fill(t("turn.ofWindow"), { n: contextPct() }));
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
    maxContext,
    compacting: () => context()?.compacting === true,
    canResume,
    contextTip,
    planTip,
  };

  return (
    <View class="shrink-0" accessibilityLabel="turn-status">
      {expanded() ? (
        <ExpandedPanel turn={turn} expanded={expanded} activityOpen={activityOpen} />
      ) : (
        <CompactStrip turn={turn} expanded={expanded} />
      )}
    </View>
  );
}
