import { Scroll, Text, View, signal } from "nsh";
import {
  Accordion,
  AccordionHeader,
  AccordionItem,
  AccordionPanel,
  AccordionTrigger,
  Checkbox,
  Progress,
  Tree,
  type TreeEntry,
  type TreeItem,
} from "nsh/base";
import { currentTask, generateTaskPlan, isGeneratingPlan, planGenerateError } from "../../chat";
import { fmtDate, fmtInt } from "../../format";
import { GLYPH_SIZE, Glyph } from "../../glyph";
import type { IconName } from "../../icons";
import { onPanelLeave } from "../../panels";
import { appKind, phaseTitle, pipelineProject } from "../../pipeline";
import {
  planFor,
  planPercent,
  type PlanProgress,
  type PlanSection,
  type PlanStepState,
} from "../../plan-progress";
import { selectedTaskId, t } from "../../store";
import { BAR_INDICATOR, BAR_TRACK, Ring } from "../../ui/data";
import { ActionButton, DISABLED, FOCUS, fill, round, scopedTrack } from "../../ui/kit";
import { Badge, CollapsibleSection, EmptyState, ErrorBanner, Fact, GoalBadge, StateBadge } from "../../ui/surfaces";
import { PhaseBadge, PipelinePlan } from "./PipelinePlan";
import { NoContext, PANEL_SCROLLBAR } from "./parts";

type StepState = PlanStepState;

const GOAL_STATUS_KEYS: Record<string, string> = {
  active: "goal.status.active",
  paused: "goal.status.paused",
  blocked: "goal.status.blocked",
  budgetLimited: "goal.status.budgetLimited",
  complete: "goal.status.complete",
};

const STEP_MARK: Record<StepState, { icon: IconName; tone: "success" | "primary" | "destructive" | "neutral" }> = {
  done: { icon: "CheckCircle2", tone: "success" },
  running: { icon: "Loader2", tone: "primary" },
  failed: { icon: "XCircle", tone: "destructive" },
  pending: { icon: "Circle", tone: "neutral" },
};

const openStepIds = signal<string[]>([]);
const expandedPhases = signal<string[]>(["phase:current"]);
onPanelLeave("task-plan", () => {
  openStepIds.set([]);
  expandedPhases.set(["phase:current"]);
});

function StepCheckbox(props: { state: StepState; title: string }) {
  const checked = () => props.state === "done";
  const mixed = () => props.state === "running";
  return (
    <Checkbox
      accessibilityLabel={props.title}
      checked={checked()}
      indeterminate={mixed()}
      disabled
      class="shrink-0 flex-row items-center pt-0.5"
      indicatorClass={`size-4 items-center justify-center border border-border bg-input checked:border-primary checked:bg-primary indeterminate:border-primary indeterminate:bg-primary/20 ${round("chip")}`}
      indicator={
        checked() ? (
          <Glyph name="Check" size={GLYPH_SIZE.badge} color="primary-foreground" />
        ) : mixed() ? (
          <Glyph name="Minus" size={GLYPH_SIZE.badge} color="primary" />
        ) : undefined
      }
    />
  );
}

function GenerateButton(props: { taskId: string; regenerate?: boolean; small?: boolean }) {
  const busy = () => isGeneratingPlan(props.taskId);
  const label = (): string =>
    busy()
      ? t("task.planGenerating")
      : props.regenerate === true
        ? t("task.planRegenerate")
        : t("task.planGenerate");
  return (
    <ActionButton
      icon={busy() ? "Loader2" : "Sparkles"}
      label={label()}
      accessibilityLabel="plan-generate"
      hint={props.regenerate === true ? t("task.planRegenerateHint") : undefined}
      small={props.small === true}
      disabled={busy()}
      onPress={() => generateTaskPlan(props.taskId)}
    />
  );
}

function Summary(props: { taskId: string; plan: PlanProgress }) {
  const plan = () => props.plan;
  const failed = () => plan().sections.reduce((count, section) => count + section.steps.filter((step) => step.state === "failed").length, 0);
  const pending = () => plan().total - plan().done - plan().running - failed();
  return (
    <View accessibilityLabel="plan-summary" class="flex-row items-center gap-3 border-b border-border/60 pb-3">
      <Ring
        ratio={plan().total === 0 ? 0 : plan().done / plan().total}
        size={54}
        tone={plan().total > 0 && plan().done === plan().total ? "success" : "primary"}
        text={`${plan().done}/${plan().total}`}
        label={`${plan().done}/${plan().total} ${t("task.stepDone")}`}
      />
      <View class="min-w-0 flex-1 gap-1.5">
        <View class="flex-row items-center justify-between gap-2">
          <Text class="text-xs font-medium text-foreground">{t("panel.plan")}</Text>
          <View class="flex-row items-center gap-2">
            <Text class="font-mono text-xs font-semibold tabular-nums text-foreground">{`${plan().pct}%`}</Text>
            {props.taskId === "" ? null : <GenerateButton taskId={props.taskId} regenerate small />}
          </View>
        </View>
        <Progress
          accessibilityLabel="plan-overall-progress"
          value={plan().pct}
          trackClass="h-1.5 w-full overflow-hidden rounded-full bg-muted"
          indicatorClass="h-1.5 rounded-full bg-primary"
        />
        {plan().current === undefined ? null : (
          <Text class="min-w-0 truncate text-xs text-muted-foreground" accessibilityLabel="plan-current">
            {`${t("task.planCurrentSection")}: ${plan().currentSection ?? ""} · ${plan().current}`}
          </Text>
        )}
        <View class="flex-row flex-wrap gap-1">
          {plan().running > 0 ? <Badge tone="primary" text={`${t("task.stepRunning")} ${plan().running}`} /> : null}
          {pending() > 0 ? <Badge text={`${t("task.stepPending")} ${pending()}`} /> : null}
          {failed() > 0 ? <Badge tone="bad" text={`${t("task.stepFailed")} ${failed()}`} /> : null}
        </View>
      </View>
    </View>
  );
}

function SectionHeader(props: { section: PlanSection; index: number }) {
  const section = () => props.section;
  const complete = () => section().total > 0 && section().done === section().total;
  return (
    <View class="gap-1.5" accessibilityLabel={`plan-section ${props.index + 1}`}>
      <View class="flex-row items-center gap-2">
        <Ring
          ratio={section().total === 0 ? 0 : section().done / section().total}
          size={34}
          tone={complete() ? "success" : "primary"}
          text={`${section().done}/${section().total}`}
          label={`${section().title} ${section().done}/${section().total}`}
          textClass="text-xs font-semibold tabular-nums text-foreground"
        />
        <View class="min-w-0 flex-1 gap-1">
          <View class="flex-row items-center justify-between gap-2">
            <Text class="min-w-0 flex-1 truncate text-xs font-medium text-foreground">{section().title}</Text>
            <Text class="shrink-0 font-mono text-xs tabular-nums text-muted-foreground">
              {fill(t("task.planStepsCount"), { done: section().done, total: section().total })}
            </Text>
          </View>
          <Progress
            accessibilityLabel={`plan-section-progress ${props.index + 1}`}
            value={section().pct}
            trackClass={BAR_TRACK}
            indicatorClass={BAR_INDICATOR}
          />
        </View>
        {section().running > 0 ? (
          <Badge tone="primary" text={`${t("task.stepRunning")} ${section().running}`} />
        ) : complete() ? (
          <Badge tone="ok" text={t("state.done")} />
        ) : null}
      </View>
    </View>
  );
}

function SectionSteps(props: { taskId: string; section: PlanSection; sectionIndex: number }) {
  const keyOf = (index: number) => `${props.taskId}:${props.sectionIndex}:${index}`;
  const stepLabel = (index: number): string =>
    props.sectionIndex === 0 ? `plan-step ${index + 1}` : `plan-step ${props.sectionIndex + 1}.${index + 1}`;
  const detailLabel = (index: number): string =>
    props.sectionIndex === 0 ? `plan-step-detail ${index + 1}` : `plan-step-detail ${props.sectionIndex + 1}.${index + 1}`;
  return (
    <Accordion
      multiple
      value={openStepIds()}
      onChange={(event) => openStepIds.set(event.value)}
      class="gap-1"
      accessibilityLabel={props.sectionIndex === 0 ? "plan-steps-accordion" : `plan-steps-accordion ${props.sectionIndex + 1}`}
    >
      {props.section.steps.map((step, index) => {
        const itemKey = keyOf(index);
        const mark = STEP_MARK[step.state];
        return (
          <AccordionItem value={itemKey} class="overflow-hidden border-b border-border/50 last:border-b-0">
            <AccordionHeader level={3}>
              <AccordionTrigger
                accessibilityLabel={stepLabel(index)}
                class={`w-full flex-row items-start gap-2 px-1.5 py-2 text-start hover:bg-accent/40 ${FOCUS} ${DISABLED} ${round("control")}`}
              >
                <StepCheckbox state={step.state} title={step.title} />
                <View class="pt-0.5">
                  <Glyph name={mark.icon} size={GLYPH_SIZE.action} tone={mark.tone} />
                </View>
                <Text class="min-w-0 flex-1 text-xs leading-snug text-foreground">{step.title}</Text>
                <StateBadge state={step.state} text={t(`state.${step.state}`)} />
              </AccordionTrigger>
            </AccordionHeader>
            <AccordionPanel reveal accessibilityLabel={step.title}>
              <View class="flex-row items-center justify-between px-7 pb-2 pt-0.5" accessibilityLabel={detailLabel(index)}>
                <Text class="text-xs tabular-nums text-muted-foreground">{fill(t("task.stepOrder"), { n: index + 1 })}</Text>
                <Text class="font-mono text-xs text-muted-foreground">{t(`state.${step.state}`)}</Text>
              </View>
            </AccordionPanel>
          </AccordionItem>
        );
      })}
    </Accordion>
  );
}

function PlanSections(props: { taskId: string; plan: PlanProgress }) {
  return (
    <View class="gap-2" accessibilityLabel="plan-sections">
      <Text class="text-xs font-medium uppercase tracking-wide text-muted-foreground">{t("task.planSections")}</Text>
      {props.plan.sections.map((section, index) => (
        <View class="gap-1.5" accessibilityLabel={`plan-section-block ${index + 1}`}>
          <SectionHeader section={section} index={index} />
          <SectionSteps taskId={props.taskId} section={section} sectionIndex={index} />
        </View>
      ))}
    </View>
  );
}

function PhaseTree(props: { stages: NonNullable<ReturnType<typeof pipelineProject>>["pipeline"] }) {
  const stages = () => props.stages?.stages ?? [];
  if (stages().length === 0) return null;
  const items = (): TreeItem[] =>
    stages().map((stage) => ({
      id: `stage:${stage.id}`,
      label: phaseTitle(stage),
      children: (stage.produces ?? []).map((path, idx) => ({ id: `artifact:${stage.id}:${idx}`, label: path })),
    }));
  const stageMap = () => new Map(stages().map((s) => [`stage:${s.id}`, s]));
  const visibleCount = () => {
    let count = stages().length;
    for (const s of stages()) {
      if (expandedPhases().includes(`stage:${s.id}`)) count += (s.produces ?? []).length;
    }
    return count;
  };
  return (
    <View class="border-b border-border/60 pb-2" accessibilityLabel="plan-phases-tree">
      <Tree
        accessibilityLabel="plan-tree"
        items={items()}
        expanded={expandedPhases()}
        onExpandedChange={(event) => expandedPhases.set(event.expanded)}
        style={{ height: Math.max(36, Math.min(220, visibleCount() * 30)) }}
        itemClass={`h-7 flex-row items-center gap-2 px-2 hover:bg-accent/40 selected:bg-accent/60 ${FOCUS} ${round("chip")}`}
        renderItem={(entry: TreeEntry) => {
          const stage = stageMap().get(entry.id);
          const done = stage?.status === "passed";
          const active = stage?.status === "working" || stage?.status === "checking";
          return (
            <View class="min-w-0 flex-1 flex-row items-center gap-2" style={{ paddingLeft: entry.depth * 14 }}>
              {stage ? (
                <StepCheckbox state={done ? "done" : active ? "running" : stage.status === "failed" ? "failed" : "pending"} title={entry.label} />
              ) : (
                <Glyph name="FileText" size={GLYPH_SIZE.badge} tone="neutral" />
              )}
              <Text class="min-w-0 flex-1 truncate text-xs text-foreground">{entry.label}</Text>
              {stage ? <PhaseBadge status={stage.status} /> : null}
            </View>
          );
        }}
      />
    </View>
  );
}

function Meter(props: { label: string; value: string; ratio: number | null; testId: string }) {
  return (
    <View class="min-w-0 flex-1 gap-1" style={{ minWidth: 120 }}>
      <Text class="text-xs text-muted-foreground">{props.label}</Text>
      <Text class="text-sm font-semibold tabular-nums text-foreground">{props.value}</Text>
      {props.ratio === null ? null : (
        <Progress accessibilityLabel={props.testId} value={props.ratio} trackClass={BAR_TRACK} indicatorClass={BAR_INDICATOR} />
      )}
    </View>
  );
}

function GoalCard() {
  const goal = () => currentTask()?.goal ?? null;
  const status = () => goal()?.status ?? "active";
  const plan = () => planFor(selectedTaskId() ?? "");
  return (
    <View class="gap-2.5 border-t border-border/60 pt-3" accessibilityLabel="plan-goal">
      <View class="flex-row items-center gap-2">
        <Glyph name="Target" size={GLYPH_SIZE.section} tone="primary" />
        <Text class="min-w-0 flex-1 text-xs font-medium text-muted-foreground">{t("task.goalObjective")}</Text>
        <GoalBadge status={status()} text={t(GOAL_STATUS_KEYS[status()] ?? "state.failed")} />
      </View>
      <Text class="text-sm text-foreground">{goal()?.objective ?? ""}</Text>
      {plan().total > 0 ? (
        <View class="gap-1" accessibilityLabel="plan-goal-progress">
          <View class="flex-row items-baseline justify-between gap-2">
            <Text class="text-xs text-muted-foreground">{t("task.progress")}</Text>
            <Text class="font-mono text-xs font-semibold tabular-nums text-foreground">{`${plan().pct}% · ${plan().done}/${plan().total}`}</Text>
          </View>
          <Progress
            accessibilityLabel="plan-goal-plan-progress"
            value={plan().pct}
            trackClass={BAR_TRACK}
            indicatorClass={BAR_INDICATOR}
          />
          {plan().current === undefined ? null : (
            <Text class="text-xs text-muted-foreground" accessibilityLabel="plan-goal-current">
              {`${t("task.planCurrentSection")}: ${plan().currentSection ?? ""} · ${plan().current}`}
            </Text>
          )}
        </View>
      ) : null}
      <View class="flex-row flex-wrap gap-3">
        <Meter
          label={t("task.tokens")}
          value={
            (goal()?.tokenBudget ?? 0) > 0
              ? `${fmtInt(goal()?.tokensUsed ?? 0)} / ${fmtInt(goal()?.tokenBudget ?? 0)}`
              : t("task.goalNoBudget").replace("{used}", fmtInt(goal()?.tokensUsed ?? 0))
          }
          ratio={(goal()?.tokenBudget ?? 0) > 0 ? planPercent(goal()?.tokensUsed ?? 0, goal()?.tokenBudget ?? 0) : null}
          testId="plan-token-progress"
        />
        <Meter
          label=""
          value={t("task.goalTurns")
            .replace("{used}", fmtInt(goal()?.turnsUsed ?? 0))
            .replace("{max}", fmtInt(goal()?.maxTurns ?? 0))}
          ratio={planPercent(goal()?.turnsUsed ?? 0, goal()?.maxTurns ?? 0)}
          testId="plan-turn-progress"
        />
      </View>
      <Fact layout="stacked" label={t("settings.goalAutoContinue")} value={goal()?.autoContinue === true ? t("common.yes") : t("common.no")} />
      {goal()?.pausedForPermission === true ? (
        <View class="flex-row items-center gap-2" accessibilityLabel="plan-paused">
          <Glyph name="TriangleAlert" size={GLYPH_SIZE.action} tone="warning" />
          <Text class="min-w-0 flex-1 text-sm text-foreground">{t("goal.permissionWait")}</Text>
        </View>
      ) : null}
      <CollapsibleSection title={t("task.goalLastAudit")} defaultOpen label="plan-audit" contentClass="gap-1 border-t border-border/60 p-2.5">
        {goal()?.lastAudit === undefined ? (
          <Text class="text-sm text-muted-foreground">{t("task.goalAuditEmpty")}</Text>
        ) : (
          <View class="gap-1">
            <Text class="text-xs tabular-nums text-muted-foreground">
              {`${fmtDate(goal()?.lastAudit?.at ?? 0)} · ${goal()?.lastAudit?.model ?? ""}`}
            </Text>
            <Text class="text-sm text-foreground">
              {`${t("task.progress")}: ${goal()?.lastAudit?.progress === true ? t("common.yes") : t("common.no")} · ${t("goal.status.complete")}: ${goal()?.lastAudit?.complete === true ? t("common.yes") : t("common.no")}`}
            </Text>
            <Text class="text-sm text-foreground">{goal()?.lastAudit?.reason ?? ""}</Text>
          </View>
        )}
      </CollapsibleSection>
    </View>
  );
}

export function Plan() {
  const track = scopedTrack();
  const taskId = (): string => selectedTaskId() ?? "";
  const plan = (): PlanProgress => planFor(taskId());
  const hasGoal = (): boolean => currentTask()?.goal !== null && currentTask()?.goal !== undefined;
  const project = () => pipelineProject();
  const planError = (): string | null => (taskId() === "" ? null : planGenerateError(taskId()));

  return (
    <Scroll
      class="min-h-0 flex-1 overflow-hidden"
      contentClass="gap-3 p-3.5"
      scrollbar={PANEL_SCROLLBAR}
      accessibilityLabel="panel-body-plan"
      ref={track("dock-body:plan")}
    >
      <Text class="text-xs leading-snug text-muted-foreground">{t("ux.rebuild.planSubtitle")}</Text>
      {appKind(project()) !== null ? (
        <View class="gap-2">
          <PhaseTree stages={project()!.pipeline} />
          <PipelinePlan project={project()!} />
        </View>
      ) : null}
      {currentTask() === null && appKind(project()) !== null ? null : currentTask() === null ? (
        <NoContext icon="ListTodo" text={t("panel.openTask")} label="plan-empty" />
      ) : (
        <View class="gap-3">
          {planError() === null ? null : <ErrorBanner label="plan-generate-error" text={planError() ?? ""} compact />}
          {plan().total > 0 ? <Summary taskId={taskId()} plan={plan()} /> : null}
          {plan().total === 0 && hasGoal() && taskId() !== "" ? (
            <View class="flex-row items-center justify-end gap-2">
              <GenerateButton taskId={taskId()} regenerate={false} small />
            </View>
          ) : null}
          {plan().total > 0 ? <PlanSections taskId={taskId()} plan={plan()} /> : null}
          {hasGoal() ? (
            <GoalCard />
          ) : plan().total === 0 ? (
            <EmptyState
              icon="ListTodo"
              text={t("task.noPlan")}
              help={t("task.planEmptyHint")}
              label="plan-empty"
              action={
                taskId() === ""
                  ? undefined
                  : {
                      label: isGeneratingPlan(taskId()) ? t("task.planGenerating") : t("task.planGenerate"),
                      icon: "Sparkles",
                      accessibilityLabel: "plan-generate",
                      onPress: () => generateTaskPlan(taskId()),
                    }
              }
            />
          ) : null}
        </View>
      )}
    </Scroll>
  );
}
