import { Scroll, cleanup, computed, signal, Text, View, type ViewRef } from "nsh";
import { canContinue, cancelChat, closeTask, continueTurn, conversation, currentProject, currentTask, hasOlderEvents, isTurning, liveTurnOutcome, loadOlder, loadingOlder, openError, orphanPatches, pendingApproval, pendingRefusal, questionItems, setPermissionMode, taskOutcome, taskTurnContext } from "../chat";
import { Button, Menu, MenuItem, MenuSeparator, Progress, Scrollbar, Select } from "nsh/base";
import { TextField, SelectTrigger, selectItem, selectPopup } from "../ui/inputs";
import { ActionButton, ActionToolbar, ActionToolbarGroup, DISABLED, FOCUS, IconButton, Tip, fullTip, round, scopedTrack } from "../ui/kit";
import { EmptyState, ErrorBanner, Fact, GoalBadge, StateBadge, SummaryLine } from "../ui/surfaces";
import { ConfirmDialog, Drawer } from "../ui/overlays";
import { PermissionPicker, permissionIcon, permissionLabelKey, permissionTone, normalizePermissionMode } from "../ui/permission-picker";
import { fmtCost, fmtInt, fmtTokens, fmtWhen } from "../format";
import { goalAuditFor, goalAuditLine } from "../goal-audit";
import { failureFor, openPath } from "../fsopen";
import { centerWidth } from "../panels";
import { planFor } from "../plan-progress";
import { GLYPH_SIZE, Glyph, GlyphTile } from "../glyph";
import type { IconName } from "../icons";
import { leaveTask, selectedTaskId, settingBool, settings, snapshot, t } from "../store";
import { applyGoalTemplate, canCloseTask, canDeleteTask, canRetryTask, cancelDelete, cancelGoalEdit, clearGoal, clearTaskPermissions, confirmDelete, counters, deleteGoalTemplate, deleteTarget, goalDraft, goalEditing, goalError, goalSaving, goalTemplatesList, isTurnLive, openGoalEdit, requestDelete, runTaskAction, saveGoal, saveGoalTemplate, selectedGoalTemplateId, setGoalField, taskActionError, taskBusy, toggleGoalPause } from "../taskview";
import { ApprovalCard } from "./chat/ApprovalCard";
import { contentColumn, contentColumnClass as sharedColumnClass } from "./chat/column";
import { Composer, focusTaskComposer } from "./chat/Composer";
import { PatchReview } from "./chat/PatchReview";
import { QuestionsPager } from "./chat/QuestionCard";
import { RefusalCard, TimelineEntry } from "./chat/Messages";
import { groupTimeline } from "./chat/timeline";
import { shownState, stateText } from "./chat/TurnStatus";
import { VirtualTimeline } from "./chat/VirtualTimeline";

export const NO_COUNT = "—";

const frameHeight = signal(0);
const questionsHeight = signal(0);
const headerHeight = signal(0);
const goalHeight = signal(0);
const goalHeadHeight = signal(0);
const goalErrorHeight = signal(0);
const goalFooterHeight = signal(0);
const approvalHeight = signal(0);
const refusalHeight = signal(0);
const composerHeight = signal(0);
const menuOpen = signal(false);
const detailsOpen = signal(false);
const QUESTIONS_MIN = 180;
/** Usable goal-region reference; not a floor on the room cap. */
export const GOAL_MIN = 120;
const GOAL_SCROLLBAR = {
  mode: "always",
  vertical: {
    class: "absolute inset-y-0 end-0 w-2 p-0.5",
    thumbClass: "w-full rounded-full bg-foreground/25 hover:bg-foreground/40",
    accessibilityLabel: "goal-scroll-bar",
  },
} as const;

const timelineReserve = (): number => Math.max(96, Math.round(frameHeight() * 0.25));
const goalRoom = (): number | undefined => {
  if (frameHeight() <= 0) return undefined;
  const available = frameHeight() - headerHeight() - refusalHeight() - approvalHeight() - composerHeight() - timelineReserve();
  return Math.max(0, available);
};
const goalBounds = (): { maxHeight: number } | undefined => {
  const room = goalRoom();
  return room === undefined ? undefined : { maxHeight: room };
};
const goalScrollRoom = (): number | undefined => {
  const room = goalRoom();
  if (room === undefined) return undefined;
  return Math.max(0, room - goalHeadHeight() - (goalError() === null ? 0 : goalErrorHeight()) - (goalEditing() ? goalFooterHeight() : 0));
};
const goalScrollStyle = (): { maxHeight: number } | undefined => {
  const room = goalScrollRoom();
  return room === undefined ? undefined : { maxHeight: room };
};

const GOAL_STATUS_KEYS: Record<string, string> = {
  active: "goal.status.active",
  paused: "goal.status.paused",
  blocked: "goal.status.blocked",
  budgetLimited: "goal.status.budgetLimited",
  complete: "goal.status.complete",
};
const contentColumnClass = (): string => sharedColumnClass(settingBool("wideChat"));
const taskPath = (): string => currentProject()?.sourceRoot || currentProject()?.targetPath || "";
const percent = (used: number, of: number): number => (of > 0 ? Math.min(100, Math.round((used / of) * 100)) : 0);

function HeaderActions() {
  const id = () => currentTask()?.id ?? "";
  const state = () => currentTask()?.state ?? "";
  const turning = () => isTurning(id());
  const busy = () => taskBusy() !== null;
  const folder = () => taskPath();
  const hasClosing = () => canCloseTask(state(), turning()) || isTurnLive(state(), turning()) || canDeleteTask(state(), turning());
  const permissionMenuOpen = signal(false);
  const mode = () => normalizePermissionMode(currentTask()?.permissionMode);
  const MENU_ITEM = `flex-row items-center gap-2 px-2.5 py-1.5 text-xs text-popover-foreground hover:bg-accent focus:bg-accent ${round("control")}`;
  const choosePermission = (next: string, confirmed: boolean): void => {
    if (next === "auto" && !confirmed) return;
    setPermissionMode(next, next === "auto" && confirmed);
    if (next === "safety" && id()) clearTaskPermissions(id());
  };
  const cancel = (): void => {
    if (turning()) cancelChat(id());
    else runTaskAction("cancel", id());
  };

  return (
    <ActionToolbar class="max-w-full shrink-0 flex-row flex-wrap items-center gap-1" accessibilityLabel="task-actions">
      <PrimaryAction />
      <ActionToolbarGroup class="flex-row items-center gap-1">
        <View class="flex-row items-center gap-1" accessibilityLabel="task-permission">
          <PermissionPicker
            value={() => currentTask()?.permissionMode ?? "safety"}
            onChange={(next, confirmed) => choosePermission(next, confirmed)}
            open={() => permissionMenuOpen()}
            onOpenChange={(next) => permissionMenuOpen.set(next)}
            placement="bottom"
            align="end"
          />
        </View>
        <ActionButton icon="Info" label={t("plugins.details")} accessibilityLabel="task-details-open" small onPress={() => detailsOpen.set(true)} />
        <Tip tip={fullTip(t("task.showMore"))}>
          <Menu
            open={menuOpen()}
            onOpenChange={(event) => menuOpen.set(event.open)}
            align="end"
            popupClass={`min-w-52 border border-border bg-popover p-1 shadow-md ${round("control")}`}
            trigger={
              <Button
                accessibilityLabel="task-actions-menu"
                expanded={menuOpen()}
                hasPopup
                class={`size-8 items-center justify-center hover:bg-accent active:bg-accent/80 ${FOCUS} ${DISABLED} ${round("control")}`}
              >
                <Glyph name="Ellipsis" size={GLYPH_SIZE.action} tone="neutral" />
              </Button>
            }
          >
            <MenuItem accessibilityLabel="task-open-folder" disabled={folder() === ""} onSelect={() => openPath("task", folder())} class={`${MENU_ITEM} disabled:opacity-50`}>
              <Glyph name="FolderOpen" size={GLYPH_SIZE.badge} tone="neutral" />
              <Text class="text-xs text-popover-foreground">{t("common.openFolder")}</Text>
            </MenuItem>
            {!turning() && !isTurnLive(state(), turning()) ? (
              <MenuItem accessibilityLabel="task-set-goal" onSelect={openGoalEdit} class={MENU_ITEM}>
                <Glyph name="Target" size={GLYPH_SIZE.badge} tone="neutral" />
                <Text class="text-xs text-popover-foreground">{currentTask()?.goal === null || currentTask()?.goal === undefined ? t("task.setGoal") : t("task.goalEdit")}</Text>
              </MenuItem>
            ) : null}
            <MenuItem accessibilityLabel="task-permission-mode" onSelect={() => permissionMenuOpen.set(true)} class={MENU_ITEM}>
              <Glyph name={permissionIcon(mode())} size={GLYPH_SIZE.badge} tone={permissionTone(mode())} />
              <Text class="min-w-0 flex-1 truncate text-xs text-popover-foreground">{`${t("task.permissionMode")}: ${t(permissionLabelKey(mode()))}`}</Text>
            </MenuItem>
            <MenuSeparator class="my-1 h-px bg-border" />
            <MenuItem accessibilityLabel="task-export" disabled={busy()} onSelect={() => runTaskAction("export", id())} class={`${MENU_ITEM} disabled:opacity-50`}>
              <Glyph name="Download" size={GLYPH_SIZE.badge} tone="neutral" />
              <Text class="text-xs text-popover-foreground">{t("task.export")}</Text>
            </MenuItem>
            {canRetryTask(state(), turning()) ? (
              <MenuItem accessibilityLabel="task-retry" disabled={busy()} onSelect={() => runTaskAction("retry", id())} class={`${MENU_ITEM} disabled:opacity-50`}>
                <Glyph name="RotateCcw" size={GLYPH_SIZE.badge} tone="neutral" />
                <Text class="text-xs text-popover-foreground">{t("task.startOver")}</Text>
              </MenuItem>
            ) : null}
            {hasClosing() ? <MenuSeparator class="my-1 h-px bg-border" /> : null}
            {canCloseTask(state(), turning()) ? (
              <MenuItem accessibilityLabel="task-close" onSelect={() => { closeTask(id()); leaveTask(); }} class={MENU_ITEM}>
                <Glyph name="SquareX" size={GLYPH_SIZE.badge} tone="neutral" />
                <Text class="text-xs text-popover-foreground">{t("common.close", "closeAction")}</Text>
              </MenuItem>
            ) : null}
            {isTurnLive(state(), turning()) ? (
              <MenuItem accessibilityLabel="task-cancel" disabled={!turning() && busy()} onSelect={cancel} destructive class={`${MENU_ITEM} text-destructive hover:bg-destructive/10 disabled:opacity-50`}>
                <Glyph name="CircleStop" size={GLYPH_SIZE.badge} tone="destructive" />
                <Text class="text-xs text-destructive">{t("task.cancel")}</Text>
              </MenuItem>
            ) : null}
            {canDeleteTask(state(), turning()) ? (
              <MenuItem accessibilityLabel="task-delete" destructive disabled={busy()} onSelect={() => requestDelete(id())} class={`${MENU_ITEM} text-destructive hover:bg-destructive/10 disabled:opacity-50`}>
                <Glyph name="Trash2" size={GLYPH_SIZE.badge} tone="destructive" />
                <Text class="text-xs text-destructive">{t("task.delete")}</Text>
              </MenuItem>
            ) : null}
          </Menu>
        </Tip>
      </ActionToolbarGroup>
    </ActionToolbar>
  );
}

function PrimaryAction() {
  const id = () => currentTask()?.id ?? "";
  const state = () => currentTask()?.state ?? "";
  const turning = () => isTurning(id());
  const action = (): { icon: IconName; labelKey: string; label: string; primary?: boolean; destructive?: boolean; onPress: () => void } | null => {
    if (isTurnLive(state(), turning())) {
      return {
        icon: "CircleStop",
        labelKey: "chat.stop",
        label: "task-stop",
        destructive: true,
        onPress: () => {
          if (turning()) cancelChat(id());
          else runTaskAction("cancel", id());
        },
      };
    }
    if (state() === "awaiting-user") {
      return { icon: "MessageSquare", labelKey: "chat.answer", label: "task-answer", primary: true, onPress: focusTaskComposer };
    }
    if (canContinue(state()) && !turning()) {
      return { icon: "Play", labelKey: "task.continue", label: "task-continue", primary: true, onPress: () => continueTurn(id()) };
    }
    return null;
  };
  const current = action();
  if (current === null) return null;
  return (
    <View accessibilityLabel="task-primary">
      <ActionButton
        icon={current.icon}
        label={t(current.labelKey)}
        accessibilityLabel={current.label}
        primary={current.primary === true}
        destructive={current.destructive === true}
        onPress={current.onPress}
      />
    </View>
  );
}

function CounterSummary() {
  const task = () => currentTask();
  return (
    <View class="flex-row flex-wrap items-center gap-x-3 gap-y-1 pt-1" accessibilityLabel="task-counters">
      <Text class="text-xs text-muted-foreground" accessibilityLabel="task-date">{fmtWhen(task()?.createdAt ?? 0, t)}</Text>
      <View class="h-3 w-px shrink-0 bg-border/60" />
      <Text class="text-xs text-muted-foreground">{t("task.cost")}</Text>
      <Text class="text-xs font-medium tabular-nums text-foreground" accessibilityLabel="counter-cost">{fmtCost(task()?.costUsd, task()?.costKnown, t("task.costUnknown"))}</Text>
    </View>
  );
}

function DetailsSheet() {
  const task = () => currentTask();
  const context = () => taskTurnContext(task()?.id ?? "");
  const tokensText = (): string => ((task()?.tokensIn ?? 0) > 0 || (task()?.tokensOut ?? 0) > 0 ? `${fmtTokens(task()?.tokensIn ?? 0)} → ${fmtTokens(task()?.tokensOut ?? 0)}` : NO_COUNT);
  const cachedText = (): string => fmtTokens(context()?.cacheTokens ?? 0);
  const callsText = (): string => (counters() === null ? NO_COUNT : fmtInt(counters()?.calls ?? 0));
  const delegationsText = (): string => (counters() === null ? NO_COUNT : fmtInt(counters()?.delegations ?? 0));
  return (
    <Drawer open={detailsOpen()} testID="task-details-sheet" title={t("plugins.details")} titleAccessibilityLabel="task-details-title" closeLabel="task-details-close" width={420} onClose={() => detailsOpen.set(false)}>
      {detailsOpen() ? (
        <Scroll class="min-h-0 flex-1" contentClass="gap-2 pb-4" accessibilityLabel="task-details-scroll">
          <View class="gap-2" accessibilityLabel="counter-cost"><SummaryLine label={t("task.cost")} value={fmtCost(task()?.costUsd, task()?.costKnown, t("task.costUnknown"))} /></View>
          <View class="gap-2" accessibilityLabel="counter-tokens"><SummaryLine label={t("task.tokens")} value={tokensText()} /></View>
          {(context()?.cacheTokens ?? 0) > 0 ? (
            <View class="gap-2" accessibilityLabel="counter-cached"><SummaryLine label={t("task.cachedTokens")} value={cachedText()} /></View>
          ) : null}
          <View class="gap-2" accessibilityLabel="counter-calls"><SummaryLine label={t("task.calls")} value={callsText()} /></View>
          <View class="gap-2" accessibilityLabel="counter-delegations"><SummaryLine label={t("task.delegations")} value={delegationsText()} /></View>
        </Scroll>
      ) : null}
    </Drawer>
  );
}

function Header() {
  const wideRow = () => centerWidth() - 16 >= 640;
  return (
    <View class="shrink-0 border-b border-border/60 py-3" onLayout={(event) => headerHeight.set(Math.round(event.bounds.size.height))} accessibilityLabel="task-header">
      <View class={`${contentColumn(settingBool("wideChat"))} gap-1.5`} accessibilityLabel="task-header-column">
        <View class={`gap-2 ${wideRow() ? "flex-row items-center justify-between gap-4" : "flex-col items-start"}`}>
          <View class={`min-w-0 flex-row items-center gap-2.5 ${wideRow() ? "flex-1" : "w-full"}`}>
            <Tip tip={fullTip(currentTask()?.title || currentTask()?.request || "")} class="min-w-0 shrink">
              <Text class="line-clamp-1 min-w-0 text-lg font-semibold tracking-tight text-foreground" accessibilityLabel="task-title">
                {currentTask()?.title || currentTask()?.request || ""}
              </Text>
            </Tip>
            <StateBadge label="task-state" state={shownState()} text={stateText(shownState())} />
            {taskBusy() === null ? null : <Text class="shrink-0 text-xs text-muted-foreground">{t("integrations.local.working")}</Text>}
          </View>
          <HeaderActions />
        </View>
        {taskActionError() !== null || failureFor("task", taskPath()) !== null ? (
          <ErrorBanner label="task-action-error" text={taskActionError() ?? failureFor("task", taskPath()) ?? ""} compact />
        ) : null}
        <CounterSummary />
      </View>
    </View>
  );
}

function GoalField(props: { label: string; value: string; onChange: (value: string) => void; multiline?: boolean }) {
  return (
    <TextField
      field={props.label}
      label={props.label}
      value={props.value}
      multiline={props.multiline === true}
      // The multiline objective grows to its bound, then scrolls its own text; single-line fields
      // keep the kit's `h-9`.
      class={props.multiline === true ? "min-h-20 max-h-40 py-2" : "h-9"}
      onChange={props.onChange}
    />
  );
}

function GoalForm() {
  const templates = () => goalTemplatesList();
  const templateItems = () => [{ value: "", title: t("task.goalTemplatePick") }, ...templates().map((item) => ({ value: item.id, title: item.name }))];
  const selectedTitle = () => templates().find((item) => item.id === selectedGoalTemplateId())?.name ?? t("task.goalTemplatePick");
  return (
    <View class="min-h-0 flex-1 flex-col gap-2.5" accessibilityLabel="goal-form">
      <Scroll class="min-h-0 flex-1 overflow-hidden" style={goalScrollStyle()} contentClass="gap-2.5" scrollbar={GOAL_SCROLLBAR} accessibilityLabel="goal-form-scroll">
        <View class="shrink-0 gap-2.5">
          <View class="flex-row flex-wrap items-center gap-2">
            <View class="min-w-44 flex-1">
              <Select
                accessibilityLabel={t("task.goalTemplates")}
                value={selectedGoalTemplateId()}
                items={templateItems()}
                onChange={(event) => { if (event.value !== null) applyGoalTemplate(event.value); }}
                popupClass={selectPopup()}
                itemClass={selectItem()}
                trigger={<SelectTrigger compact value={selectedTitle()} />}
              />
            </View>
            <ActionButton icon="Save" label={t("task.goalTemplateSave")} accessibilityLabel="goal-template-save" small disabled={goalDraft().objective.trim() === ""} onPress={saveGoalTemplate} />
            {selectedGoalTemplateId() === "" ? null : <IconButton icon="Trash2" label="goal-template-delete" hint={t("common.delete")} tone="destructive" onPress={deleteGoalTemplate} />}
          </View>
          <GoalField label={t("task.goalObjective")} value={goalDraft().objective} multiline onChange={(value) => setGoalField("objective", value)} />
          <View class="flex-row flex-wrap gap-3">
            <View class="min-w-40 flex-1"><GoalField label={t("project.goalBudget", "goal")} value={goalDraft().budget} onChange={(value) => setGoalField("budget", value)} /></View>
            <View class="min-w-40 flex-1"><GoalField label={t("settings.goalMaxTurns")} value={goalDraft().turns} onChange={(value) => setGoalField("turns", value)} /></View>
          </View>
        </View>
      </Scroll>
      <View class="shrink-0 flex-row gap-2 border-t border-border/60 pt-2.5" onLayout={(event) => goalFooterHeight.set(Math.round(event.bounds.size.height))}>
        <ActionButton icon="Save" label={goalSaving() ? t("settings.saving") : t("common.save")} accessibilityLabel="goal-save" primary disabled={goalSaving() || isTurning(currentTask()?.id ?? "")} onPress={saveGoal} />
        <ActionButton icon="X" label={t("common.cancel")} accessibilityLabel="goal-cancel" onPress={cancelGoalEdit} />
      </View>
    </View>
  );
}

function GoalCard() {
  const goal = () => currentTask()?.goal ?? null;
  const turning = () => isTurning(currentTask()?.id ?? "");
  const pausable = () => goal()?.status === "active" || goal()?.status === "paused";
  const statusText = () => t(GOAL_STATUS_KEYS[goal()?.status ?? "active"] ?? "state.failed");
  const plan = () => planFor(currentTask()?.id ?? "");
  const audit = () => goalAuditFor(currentTask()?.id ?? "", goal());

  return (
    <View class="min-h-0 flex-1 flex-col gap-2 overflow-hidden border-b border-border/60 pb-3" accessibilityLabel="task-goal">
      <View class="shrink-0 flex-row flex-wrap items-center gap-2" onLayout={(event) => goalHeadHeight.set(Math.round(event.bounds.size.height))}>
        <GlyphTile name="Target" tone="primary" small />
        <Text class="text-sm font-medium text-foreground">{t("task.goal")}</Text>
        {goal() === null ? null : <GoalBadge label="goal-status" status={goal()?.status ?? "active"} text={statusText()} />}
        <View class="min-w-0 flex-1" />
        {goal() === null || goalEditing() ? null : (
          <View class="flex-row items-center">
            {pausable() ? <IconButton icon={goal()?.status === "paused" ? "Play" : "Pause"} label={goal()?.status === "paused" ? "goal-resume" : "goal-pause"} hint={goal()?.status === "paused" ? t("task.goalResume") : t("task.goalPause")} disabled={goalSaving() || turning()} onPress={toggleGoalPause} /> : null}
            <IconButton icon="Pencil" label="goal-edit" hint={t("task.goalEdit")} disabled={goalSaving() || turning()} onPress={openGoalEdit} />
            <IconButton icon="Trash2" label="goal-clear" hint={t("task.goalClear")} tone="destructive" disabled={goalSaving() || turning()} onPress={clearGoal} />
          </View>
        )}
      </View>
      {goalError() === null ? null : (
        <View class="shrink-0" onLayout={(event) => goalErrorHeight.set(Math.round(event.bounds.size.height))}>
          <ErrorBanner label="goal-error" text={goalError() ?? ""} />
        </View>
      )}
      {goalEditing() ? (
        <GoalForm />
      ) : goal() === null ? (
        <View class="shrink-0">
          <EmptyState
            icon="Target"
            text={t("tvGoalEmpty")}
            label="goal-empty"
            action={{
              label: t("task.setGoal"),
              icon: "Target",
              accessibilityLabel: "goal-set",
              hint: t("task.setGoal"),
              onPress: openGoalEdit,
            }}
          />
        </View>
      ) : (
        <Scroll class="min-h-0 flex-1 overflow-hidden" style={goalScrollStyle()} contentClass="gap-2" scrollbar={GOAL_SCROLLBAR} accessibilityLabel="goal-summary-scroll">
          <View class="shrink-0 gap-2" accessibilityLabel="goal-summary">
            <Text class="text-sm text-foreground" accessibilityLabel="goal-objective">{goal()?.objective ?? ""}</Text>
            {(goal()?.statusReason ?? "") === "" ? null : <Text class="text-xs text-muted-foreground">{goal()?.statusReason ?? ""}</Text>}
            {plan().total > 0 ? (
              <View class="gap-1" accessibilityLabel="goal-plan-progress">
                <Text class="text-xs text-foreground" accessibilityLabel="goal-plan-summary">
                  {`${t("task.progress")}: ${plan().pct}% · ${plan().done}/${plan().total}`}
                </Text>
                <Progress
                  accessibilityLabel="goal-plan-progress-bar"
                  value={plan().pct}
                  trackClass="h-1.5 rounded-full bg-muted"
                  indicatorClass="h-1.5 rounded-full bg-primary"
                />
                {plan().current === undefined ? null : (
                  <Text class="text-xs text-muted-foreground" accessibilityLabel="goal-plan-current">
                    {`${t("task.planCurrentSection")}: ${plan().currentSection ?? ""} · ${plan().current}`}
                  </Text>
                )}
              </View>
            ) : null}
            <View class="flex-row flex-wrap gap-x-6 gap-y-2">
              <View class="min-w-40 flex-1 gap-1">
                <Text class="text-xs text-foreground" accessibilityLabel="goal-tokens">
                  {(goal()?.tokenBudget ?? 0) > 0 ? t("task.goalTokens").replace("{used}", fmtTokens(goal()?.tokensUsed ?? 0)).replace("{budget}", fmtTokens(goal()?.tokenBudget ?? 0)) : t("task.goalNoBudget").replace("{used}", fmtTokens(goal()?.tokensUsed ?? 0))}
                </Text>
                {(goal()?.tokenBudget ?? 0) > 0 ? <Progress accessibilityLabel="goal-token-progress" value={percent(goal()?.tokensUsed ?? 0, goal()?.tokenBudget ?? 0)} trackClass="h-1.5 rounded-full bg-muted" indicatorClass="h-1.5 rounded-full bg-primary" /> : null}
              </View>
              <View class="min-w-40 flex-1 gap-1">
                <Text class="text-xs text-foreground" accessibilityLabel="goal-turns">{t("task.goalTurns").replace("{used}", fmtInt(goal()?.turnsUsed ?? 0)).replace("{max}", fmtInt(goal()?.maxTurns ?? 0))}</Text>
                <Progress accessibilityLabel="goal-turn-progress" value={percent(goal()?.turnsUsed ?? 0, goal()?.maxTurns ?? 0)} trackClass="h-1.5 rounded-full bg-muted" indicatorClass="h-1.5 rounded-full bg-primary" />
              </View>
            </View>
            <Text class="text-xs text-muted-foreground" accessibilityLabel="goal-last-audit">{`${t("task.goalLastAudit")}: ${goalAuditLine(audit())}`}</Text>
          </View>
        </Scroll>
      )}
    </View>
  );
}

function Questions() {
  const id = () => selectedTaskId() ?? "";
  const items = () => questionItems(id()).filter((item) => item.answered === undefined);
  const room = (): number => (frameHeight() <= 0 ? QUESTIONS_MIN : Math.max(0, frameHeight() - headerHeight() - goalHeight() - approvalHeight() - refusalHeight() - composerHeight()));
  const height = (): number => (questionsHeight() <= 0 ? room() : Math.min(questionsHeight(), room()));
  let scroller: ViewRef | null = null;
  cleanup(() => {
    scroller = null;
  });

  return (
    <>
      {items().length === 0 ? null : (
        <View class={`relative min-h-0 ${contentColumn(settingBool("wideChat"))}`} style={{ height: height() }} accessibilityLabel="questions">
          <Scroll ref={(node) => { scroller = node; }} class="min-h-0" style={{ height: height() }} contentClass="gap-2" scrollbar={false} accessibilityLabel="questions-scroll">
            <View class="shrink-0 gap-2" onLayout={(event) => questionsHeight.set(Math.round(event.bounds.size.height))}>
              <QuestionsPager items={items} />
            </View>
          </Scroll>
          {questionsHeight() > height() ? (
            <Scrollbar scroll={scroller ?? undefined} mode="always" class="absolute inset-y-0 end-1 w-2 p-0.5" thumbClass="w-full rounded-full bg-foreground/25" accessibilityLabel="questions-bar" />
          ) : null}
        </View>
      )}
    </>
  );
}

/** The terminal reason of a turn that ended without a final reply, shown once in the transcript. */
function TurnOutcomeRow() {
  const id = () => selectedTaskId() ?? "";
  const outcome = () => (id() === "" ? null : liveTurnOutcome(id()) ?? (isTurning(id()) ? null : taskOutcome(id())));
  const key = () => {
    const value = outcome();
    return value === null || value === "completed" ? "" : `chat.outcome.${value}`;
  };
  if (key() === "") return null;
  return (
    <View class="flex-row items-center gap-2" accessibilityLabel={`turn-outcome ${outcome() ?? ""}`}>
      <Glyph name={outcome() === "cancelled" ? "CircleSlash" : "XCircle"} size={GLYPH_SIZE.badge} tone={outcome() === "failed" ? "destructive" : "neutral"} />
      <Text class="text-xs text-muted-foreground">{t(key())}</Text>
    </View>
  );
}

export function DeleteDialog() {
  const title = () => snapshot().tasks.find((row) => row.id === deleteTarget())?.title ?? "";
  return (
    <ConfirmDialog
      open={deleteTarget() !== null}
      accessibilityLabel="delete-dialog"
      title={t("task.delete")}
      icon="Trash2"
      subject={title()}
      subjectAccessibilityLabel="delete-task-title"
      message={t("task.deleteConfirm")}
      confirmLabel={t("task.delete")}
      confirmIcon="Trash2"
      confirmAccessibilityLabel="delete-confirm"
      cancelAccessibilityLabel="delete-cancel"
      destructive
      activeWhen={() => deleteTarget() !== null}
      onConfirm={confirmDelete}
      onCancel={cancelDelete}
    />
  );
}

export function TaskView() {
  const track = scopedTrack();
  const timelineItems = computed(() => groupTimeline(conversation(), { showReasoning: settings().showReasoning !== false }));
  const hasAssistantReply = (): boolean => conversation().some((row) => row.role === "assistant" && row.body.trim() !== "");
  const taskOutcomeOf = (): string | null => {
    const id = selectedTaskId() ?? "";
    return id === "" ? null : taskOutcome(id);
  };
  return (
    <View accessibilityLabel="task-view" class="min-h-0 min-w-0 w-full flex-1 flex-row items-stretch justify-center">
      {currentTask() === null ? (
        <View class="items-center justify-center p-6">
          <ActionButton icon="ArrowLeft" label={t("panel.back")} accessibilityLabel="back-to-tasks" onPress={leaveTask} />
        </View>
      ) : (
        <View accessibilityLabel="task-frame" ref={track("taskview:frame")} onLayout={(event) => frameHeight.set(Math.round(event.bounds.size.height))} class="min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-background">
          <Header />
          <View accessibilityLabel="goal-region" class={`${contentColumn(settingBool("wideChat"))} min-h-0 shrink-0 flex-col overflow-hidden pt-3`} style={goalBounds()} onLayout={(event) => goalHeight.set(Math.round(event.bounds.size.height))}><GoalCard /></View>
          <VirtualTimeline
            wide={settingBool("wideChat")}
            items={timelineItems()}
            render={(item) => <TimelineEntry item={item} />}
            onNearTop={() => { const id = selectedTaskId(); if (id !== null && hasOlderEvents(id)) loadOlder(id); }}
            header={() => (
              <View class="gap-3">
                {selectedTaskId() !== null && hasOlderEvents(selectedTaskId() ?? "") ? (
                  <View class="items-center" accessibilityLabel="history-older">
                    <ActionButton icon="History" label={loadingOlder(selectedTaskId() ?? "") ? t("tui.loading") : t("task.loadMore")} accessibilityLabel="load-older" hint={t("task.loadMore")} small disabled={loadingOlder(selectedTaskId() ?? "")} onPress={() => loadOlder(selectedTaskId() ?? "")} />
                  </View>
                ) : null}
                <View class="gap-3" accessibilityLabel="task-context">
                  {conversation().length === 0 && (currentTask()?.request ?? "") !== "" ? <Fact layout="stacked" label={t("chat.input")} value={currentTask()?.request ?? ""} clamp /> : null}
                  {hasAssistantReply() || (currentTask()?.result ?? "") === "" || (taskOutcomeOf() !== null && taskOutcomeOf() !== "completed") ? null : <Fact layout="stacked" label={t("asset.result")} value={currentTask()?.result ?? ""} clamp />}
                </View>
                {selectedTaskId() !== null && openError(selectedTaskId() ?? "") !== null ? <ErrorBanner text={openError(selectedTaskId() ?? "") ?? ""} /> : null}
              </View>
            )}
            footer={() => (
              <View class="gap-3">
                {orphanPatches().map((patch) => <PatchReview patch={() => patch} />)}
                <TurnOutcomeRow />
                {(currentTask()?.error ?? "") === "" || isTurning(currentTask()?.id ?? "") ? null : (
                  <View class="w-full min-w-0 gap-1" accessibilityLabel="message system">
                    <Text class="text-xs text-muted-foreground">{t("settings.group.system")}</Text>
                    <ErrorBanner label="task-error" text={currentTask()?.error ?? ""} compact />
                  </View>
                )}
              </View>
            )}
            empty={() => <View class="items-center py-8" accessibilityLabel="empty-history"><Text class="text-sm text-muted-foreground">{t("chat.turn.yourTurn")}</Text></View>}
          />
          <Questions />
          {pendingRefusal() === null ? null : <View class={`${contentColumn(settingBool("wideChat"))} shrink-0`} onLayout={(event) => refusalHeight.set(Math.round(event.bounds.size.height))}><RefusalCard /></View>}
          {pendingApproval() === null ? null : <View class={`${contentColumn(settingBool("wideChat"))} shrink-0`} onLayout={(event) => approvalHeight.set(Math.round(event.bounds.size.height))}><ApprovalCard /></View>}
          <View class="shrink-0" onLayout={(event) => composerHeight.set(Math.round(event.bounds.size.height))}>
            <View class={contentColumnClass()} accessibilityLabel="composer-column"><Composer /></View>
          </View>
        </View>
      )}
      <DetailsSheet />
    </View>
  );
}
