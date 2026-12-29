import { Text, View, signal, type ViewRef } from "nsh";
import { Button } from "nsh/base";
import { fmtDate, fmtUsd } from "../../format";
import { settingBool, snapshot, t } from "../../store";
import { cancelPrune, confirmPrune, previewPrune, prune, pruneBusy } from "../../sessions";
import { openWorkspaceProject, openWorkspaceTask, projectName, projectStats, sessionDescending, sessionStats, sessionsTab, workspaceProjects, workspaceSessions } from "../../workspace";
import { NativeDataTable, type DataTableCell, type DataTableHeaderCell } from "../../ui/data";
import { SegmentedTabs } from "../../ui/inputs";
import { ActionButton, DISABLED, FOCUS, fullTip, round, scopedTrack } from "../../ui/kit";
import { showAlertDialog } from "../../ui/overlays";
import { Badge, Note, SectionCard, Stat, StateBadge, TonePanel } from "../../ui/surfaces";
import { stateLabel } from "../labels";
import { SettingNumber, SettingSelect, SettingSwitch } from "./controls";

const button = `inline-flex h-7 min-h-0 shrink-0 items-center justify-center gap-1.5 border border-border bg-transparent px-2.5 text-xs font-medium hover:bg-accent ${round("control")} ${FOCUS} ${DISABLED}`;
/** Both tables switch to stacked rows below 1024 points of available width (fits inside max-w-6xl). */
const TABLE_FULL = 1024;
const projectsWidth = signal(0);
const sessionsWidth = signal(0);

/**
 * The columns of the two tables. The first column is the only flexible one (`flex-1 min-w-0`: it takes what
 * the others leave); every other column has a width of its own and never shrinks, and every cell clips what
 * does not fit (`overflow-hidden`), so a long value is cut with an ellipsis in its cell, never broken into
 * one letter per line and never over the next cell. The header and the rows use the same constants, the same
 * padding and the same gap, so the names stand over their cells.
 */
const HEAD_ROW = "flex-row items-center gap-3 border-b border-border/80 bg-muted/30 px-4 py-2 text-xs font-medium uppercase tracking-wide text-muted-foreground";

interface WorkspaceProjectRow {
  id: string;
  name: string;
  goal: string;
  provider: string;
  runtime: string;
  tasks: string;
  updated: string;
  action: string;
}

interface WorkspaceSessionRow {
  id: string;
  projectId: string;
  project: string;
  session: string;
  state: string;
  archived: boolean;
  cost: string;
  updated: string;
  action: string;
}
/** A value of a stacked row: its name and its value as separate texts. */
function Field(props: { label: string; value: string; mono?: boolean }) {
  return (
    <View class="min-w-0 flex-row items-baseline gap-1.5" tooltip={props.value === "" ? undefined : fullTip(`${props.label}: ${props.value}`)}>
      <Text class="shrink-0 whitespace-nowrap text-xs text-muted-foreground">{props.label}</Text>
      <Text class={`line-clamp-1 min-w-0 flex-1 text-xs text-foreground ${props.mono === true ? "font-mono" : ""}`}>{props.value}</Text>
    </View>
  );
}

/** One project at a narrow pane: its name and Open, then every value the table has, under its name. */
function ProjectRow(props: { project: ReturnType<typeof workspaceProjects>[number]; goal: string }) {
  const track = scopedTrack();
  const p = () => props.project;
  return (
    <View class="gap-1 border-b border-border/40 px-4 py-2.5" accessibilityLabel={`workspace-project ${p().id}`} ref={track(`projects:${p().id}:row`)}>
      <View class="flex-row items-center gap-2">
        <View class="min-w-0 flex-1" tooltip={fullTip(p().name)}>
          <Text class="line-clamp-1 min-w-0 text-sm font-medium text-foreground">{p().name}</Text>
        </View>
        <Button accessibilityLabel={`${t("settings.openProject")} ${p().id}`} onPress={() => openWorkspaceProject(p().id)} class={`${button} items-center`}>
          <Text class="line-clamp-1 text-xs text-primary">{t("settings.openProject")}</Text>
        </Button>
      </View>
      <View class="flex-row flex-wrap items-center gap-x-4 gap-y-0.5">
        <Field label={t("settings.goal")} value={props.goal} />
        <Field label={t("settings.shortcuts.group.tasks")} value={String(p().taskCount)} />
        <Field label={t("settings.updated")} value={fmtDate(p().updatedAt)} />
      </View>
      <View class="min-w-0 gap-0.5">
        <Field label={t("settings.provider")} value={`${p().provider} / ${p().model || "—"}`} mono />
        <Field label={t("tui.pick.specialistRuntime")} value={`${p().specialistRuntime} / ${p().specialistModel || "—"}`} />
      </View>
    </View>
  );
}

export function WorkspaceProjects() {
  const track = scopedTrack();
  const goalText = (goal: string): string => (t(`goal.${goal}`) === `goal.${goal}` ? goal : t(`goal.${goal}`));
  const stacked = (): boolean => projectsWidth() < TABLE_FULL;
  const rows = (): WorkspaceProjectRow[] =>
    workspaceProjects().map((p) => ({
      id: p.id,
      name: p.name,
      goal: goalText(p.goal),
      provider: `${p.provider} / ${p.model || "—"}`,
      runtime: `${p.specialistRuntime} / ${p.specialistModel || "—"}`,
      tasks: String(p.taskCount),
      updated: fmtDate(p.updatedAt),
      action: p.id,
    }));
  return <View class="min-w-0 w-full gap-4" accessibilityLabel="section-projects">
    <View class="flex-row flex-wrap gap-2">
      <Stat label={t("settings.tab.projects")} value={String(projectStats().total)} />
      <Stat label={t("settings.withSpecialist")} value={String(projectStats().withChain)} />
      <Stat label={t("settings.goals")} value={String(projectStats().goals.filter(g=>g.count>0).length)} />
    </View>
    {projectStats().goals.some((g) => g.count > 0) ? (
      <View class="flex-row flex-wrap gap-2">
        {projectStats().goals
          .filter((g) => g.count > 0)
          .map((g) => (
            <View class={`min-w-0 flex-row items-center gap-2 border border-border bg-card px-3 py-1.5 ${round("control")}`}>
              <Text class="min-w-0 shrink text-xs text-muted-foreground">{goalText(g.goal)}</Text>
              <Text class="text-xs text-foreground">{String(g.count)}</Text>
            </View>
          ))}
      </View>
    ) : null}
    <SectionCard title={t("settings.tab.projects")} icon="folder" info={t("settings.projectsInfo")} class="w-full">
      <View class="min-w-0 w-full" onLayout={(event) => projectsWidth.set(Math.round(event.bounds.size.width))}>
      {stacked() ? (
        <View accessibilityLabel="projects-rows">
          {workspaceProjects().map(p => <ProjectRow project={p} goal={goalText(p.goal)} />)}
        </View>
      ) : (
        <View class="min-w-0" accessibilityLabel="projects-table-scroll" ref={track("projects:scroll")}>
          <NativeDataTable<WorkspaceProjectRow>
            accessibilityLabel={t("settings.tab.projects")}
            columns={[
              { key: "name", title: t("settings.name", "workspaceSort"), grow: 1, minWidth: 160 },
              { key: "goal", title: t("settings.goal"), width: 112 },
              { key: "provider", title: t("settings.provider"), width: 160 },
              { key: "runtime", title: t("tui.pick.specialistRuntime"), width: 224 },
              { key: "tasks", title: t("settings.shortcuts.group.tasks"), width: 96 },
              { key: "updated", title: t("settings.updated"), width: 144 },
              { key: "action", title: "", width: 88, selectable: false },
            ]}
            data={rows()}
            rowHeight={42}
            headerHeight={34}
            rowHeader={false}
            rowSelectable={false}
            columnSelectable={false}
            resizableColumns={false}
            movableColumns={false}
            stripe
            style={{ height: Math.min(Math.max(rows().length, 1), 10) * 42 + 36 }}
            classes={{
              root: "w-full min-w-0 overflow-hidden bg-transparent",
              header: "border-b border-border/80 bg-muted/30",
              headerCell: "px-3",
              row: "border-b border-border/50 hover:bg-accent/30",
              rowOdd: "bg-muted/10",
              cell: "px-3 justify-center",
            }}
            renderHeaderCell={(cell: DataTableHeaderCell) => (
              <View class="w-full min-w-0 flex-row items-center" ref={cell.key === "action" ? undefined : track(`projects:header:${cell.key}`)}>
                <Text ref={cell.key === "action" ? undefined : track(`projects:header-text:${cell.key}`)} class="whitespace-nowrap text-xs font-medium uppercase tracking-wide text-muted-foreground">{cell.title}</Text>
              </View>
            )}
            renderCell={(cell: DataTableCell) => {
              const row = rows()[cell.row];
              if (row === undefined) return <Text class="text-xs text-muted-foreground">—</Text>;
              if (cell.key === "action") {
                return (
                  <View class="w-full min-w-0 items-start" ref={track(`projects:${row.id}:action`)}>
                    <Button accessibilityLabel={`${t("settings.openProject")} ${row.id}`} onPress={() => openWorkspaceProject(row.id)} class={`${button} items-center`}>
                      <Text class="line-clamp-1 text-xs text-primary">{t("settings.openProject")}</Text>
                    </Button>
                  </View>
                );
              }
              const val = cell.text;
              const mono = cell.key === "provider";
              return (
                <View class="w-full min-w-0" tooltip={val === "" ? undefined : fullTip(val)} ref={track(`projects:${row.id}:${cell.key}`)}>
                  <Text class={`line-clamp-1 min-w-0 text-sm text-foreground ${mono ? "font-mono" : ""}`}>{val}</Text>
                </View>
              );
            }}
          />
        </View>
      )}
      </View>
      {workspaceProjects().length ? null : (
        <View class="border-t border-border/60 px-4 py-3">
          <Note text={t("common.noResults")} />
        </View>
      )}
    </SectionCard>
  </View>;
}
const fill = (key: string, values: Record<string, number>): string =>
  Object.entries(values).reduce((text, [name, value]) => text.replace(`{${name}}`, String(value)), t(key));

/** Clean up now: preview, then Confirm (using native AlertDialog for destructive deletes) or Cancel. */
function CleanUp() {
  const state = () => prune();
  const preview = () => state().preview;
  const askConfirm = async (): Promise<void> => {
    const p = preview();
    if (!p || p.eligible <= 0) return;
    if (p.action === "delete" && settingBool("confirmDelete")) {
      const ok = await showAlertDialog({
        title: t("settings.cleanupNow"),
        description: fill("wsCleanAskDelete", { count: p.eligible, days: p.days }),
        confirmLabel: t("common.delete"),
        cancelLabel: t("common.cancel"),
        destructive: true,
      });
      if (!ok) return;
    }
    confirmPrune();
  };
  return <View class="gap-2 border-t border-border px-5 py-3" accessibilityLabel="retention-cleanup">
    <View class="flex-row flex-wrap items-center gap-2">
      <ActionButton
        small
        icon="Trash2"
        label={state().step === "previewing" || state().step === "running" ? t("settings.checking") : t("settings.cleanupNow")}
        accessibilityLabel={t("settings.cleanupNow")}
        disabled={pruneBusy() || state().step === "confirm"}
        onPress={previewPrune}
      />
      {state().step === "confirm" && (preview()?.eligible ?? 0) > 0 ? (
        <ActionButton
          small
          destructive
          icon="Check"
          label={t("common.yes")}
          accessibilityLabel="cleanup-confirm"
          onPress={() => void askConfirm()}
        />
      ) : null}
      {state().step === "confirm" ? (
        <ActionButton
          small
          icon="X"
          label={t("common.cancel")}
          accessibilityLabel="cleanup-cancel"
          onPress={cancelPrune}
        />
      ) : null}
    </View>
    {state().step === "confirm" && preview() !== null && (preview()?.days ?? 0) > 0 ? <Text class="text-sm text-foreground" accessibilityLabel="cleanup-preview">
      {(preview()?.eligible ?? 0) === 0 ? fill("wsCleanNone", { days: preview()?.days ?? 0 })
        : fill(preview()?.action === "archive" ? "wsCleanAskArchive" : "wsCleanAskDelete", { count: preview()?.eligible ?? 0, days: preview()?.days ?? 0 })}
    </Text> : null}
    {state().step === "done" && state().result !== null ? <Text class="text-sm text-foreground" accessibilityLabel="cleanup-result">
      {(state().result?.archived ?? 0) + (state().result?.deleted ?? 0) === 0 ? t("settings.cleanupNothing")
        : state().result?.action === "archive" ? fill("wsCleanDoneArchive", { count: state().result?.archived ?? 0 })
        : fill("wsCleanDoneDelete", { count: state().result?.deleted ?? 0 })}
    </Text> : null}
    {state().step === "error" ? <TonePanel tone="destructive" icon="TriangleAlert" label="cleanup-error">
      <Text class="text-sm text-foreground">{state().error ?? ""}</Text>
    </TonePanel> : null}
  </View>;
}
export function Retention() {
  return <SectionCard title={t("settings.retention")} icon="history">
    <SettingSwitch field="autoDeleteEnabled" label={t("settings.autoDeleteEnabled")} help={t("settings.help.autoDelete")} />
    <SettingNumber field="sessionRetentionDays" label={t("settings.sessionRetentionDays")} help={t("settings.sessionRetentionInfo")} />
    <SettingSelect field="retentionAction" label={t("settings.retentionAction")} options={[{value:"archive",label:t("settings.retentionArchive")},{value:"delete",label:t("settings.retentionDelete")}]} />
    <SettingSwitch field="confirmDelete" label={t("settings.confirmDelete")} />
    <CleanUp />
  </SectionCard>;
}
function SessionState(props: {
  state: string;
  archived: boolean;
  measureState?: (view: ViewRef) => void;
  measureArchived?: (view: ViewRef) => void;
}) {
  return (
    <View class="flex-row flex-wrap items-center gap-1">
      <StateBadge state={props.state} text={stateLabel(props.state)} measure={props.measureState} />
      {props.archived ? <Badge text={t("settings.archived")} measure={props.measureArchived} /> : null}
    </View>
  );
}

/** One session at a narrow pane: its title and Open, then every value under its name. */
function SessionRow(props: { task: ReturnType<typeof workspaceSessions>[number] }) {
  const track = scopedTrack();
  const task = () => props.task;
  return (
    <View class="gap-1 border-b border-border/40 px-4 py-2.5" accessibilityLabel={`workspace-session ${task().id}`} ref={track(`sessions:${task().id}:row`)}>
      <View class="flex-row items-center gap-2">
        <View class="min-w-0 flex-1" tooltip={fullTip(task().title)}>
          <Text class="line-clamp-1 min-w-0 text-sm text-foreground">{task().title}</Text>
        </View>
        <Button accessibilityLabel={`${t("task.open")} ${task().id}`} onPress={() => openWorkspaceTask(task().projectId, task().id)} class={`${button} items-center`}>
          <Text class="line-clamp-1 text-xs text-primary">{t("task.open")}</Text>
        </Button>
      </View>
      <View class="flex-row flex-wrap items-center gap-x-4 gap-y-0.5">
        <Field label={t("settings.projects")} value={projectName(task().projectId)} />
        <SessionState state={task().state} archived={task().archived} measureState={track(`sessions:${task().id}:state-badge`)} measureArchived={track(`sessions:${task().id}:archived-badge`)} />
        <Field label={t("task.cost")} value={fmtUsd(task().costUsd)} />
        <Field label={t("settings.updated")} value={fmtDate(task().updatedAt)} />
      </View>
    </View>
  );
}

function SessionSort() {
  return (
    <Button accessibilityLabel="sessions-sort-updated" onPress={() => sessionDescending.set(!sessionDescending())} class={`${button} ${FOCUS} self-start`}>
      <Text class="whitespace-nowrap text-xs text-foreground">{`${t("settings.updated")} ${sessionDescending() ? "↓" : "↑"}`}</Text>
    </Button>
  );
}

export function WorkspaceSessions() {
  const track = scopedTrack();
  const stacked = (): boolean => sessionsWidth() < TABLE_FULL;
  const rows = (): WorkspaceSessionRow[] =>
    workspaceSessions().map((task) => ({
      id: task.id,
      projectId: task.projectId,
      project: projectName(task.projectId),
      session: task.title,
      state: stateLabel(task.state),
      archived: task.archived,
      cost: fmtUsd(task.costUsd),
      updated: fmtDate(task.updatedAt),
      action: task.id,
    }));
  return <View class="min-w-0 w-full gap-4" accessibilityLabel="section-sessions">
    <SegmentedTabs value={sessionsTab()} onChange={value => sessionsTab.set(value)} options={[{value:"history",label:t("settings.history")},{value:"retention",label:t("settings.retention")}]} />
    {sessionsTab() === "retention" ? <Retention /> : <View class="min-w-0 w-full gap-4">
      <View class="flex-row flex-wrap gap-2">
        <Stat label={t("settings.sessions")} value={String(sessionStats().total)} />
        <Stat label={t("settings.archived")} value={String(snapshot().tasks.filter((task) => task.archived).length)} />
        <Stat label={t("usage.total")} value={fmtUsd(sessionStats().cost)} />
        {sessionStats().states.map(s => <Stat label={t(`state.${s.state}`)} value={String(s.count)} />)}
      </View>
      <SectionCard title={t("settings.history")} icon="history" class="w-full">
        <View class="min-w-0 w-full" onLayout={(event) => sessionsWidth.set(Math.round(event.bounds.size.width))}>
        {stacked() ? (
          <View accessibilityLabel="sessions-rows">
            <View class={HEAD_ROW}><SessionSort /></View>
            {workspaceSessions().map(task => <SessionRow task={task} />)}
          </View>
        ) : (
          <View class="min-w-0" accessibilityLabel="sessions-table-scroll" ref={track("sessions:scroll")}>
            <NativeDataTable<WorkspaceSessionRow>
              accessibilityLabel={t("settings.history")}
              columns={[
                { key: "project", title: t("settings.projects"), width: 132 },
                { key: "session", title: t("settings.session"), grow: 1, minWidth: 160 },
                { key: "state", title: t("settings.state"), width: 312 },
                { key: "cost", title: t("task.cost"), width: 96 },
                { key: "updated", title: t("settings.updated"), width: 148 },
                { key: "action", title: "", width: 88, selectable: false },
              ]}
              data={rows()}
              rowHeight={42}
              headerHeight={36}
              rowHeader={false}
              rowSelectable={false}
              columnSelectable={false}
              resizableColumns={false}
              movableColumns={false}
              stripe
              style={{ height: Math.min(Math.max(rows().length, 1), 10) * 42 + 38 }}
              classes={{
                root: "w-full min-w-0 overflow-hidden bg-transparent",
                header: "border-b border-border/80 bg-muted/30",
                headerCell: "px-3",
                row: "border-b border-border/50 hover:bg-accent/30",
                rowOdd: "bg-muted/10",
                cell: "px-3 justify-center",
              }}
              renderHeaderCell={(cell: DataTableHeaderCell) => {
                if (cell.key === "updated") {
                  return (
                    <View class="w-full min-w-0 flex-row items-center" ref={track("sessions:header:updated")}>
                      <SessionSort />
                    </View>
                  );
                }
                return (
                  <View class="w-full min-w-0 flex-row items-center" ref={cell.key === "action" ? undefined : track(`sessions:header:${cell.key}`)}>
                    <Text ref={cell.key === "action" ? undefined : track(`sessions:header-text:${cell.key}`)} class="whitespace-nowrap text-xs font-medium uppercase tracking-wide text-muted-foreground">{cell.title}</Text>
                  </View>
                );
              }}
              renderCell={(cell: DataTableCell) => {
                const row = rows()[cell.row];
                const raw = workspaceSessions()[cell.row];
                if (row === undefined || raw === undefined) return <Text class="text-xs text-muted-foreground">—</Text>;
                if (cell.key === "state") {
                  return (
                    <View class="w-full min-w-0" ref={track(`sessions:${row.id}:state`)}>
                      <SessionState state={raw.state} archived={raw.archived} measureState={track(`sessions:${row.id}:state-badge`)} measureArchived={track(`sessions:${row.id}:archived-badge`)} />
                    </View>
                  );
                }
                if (cell.key === "action") {
                  return (
                    <View class="w-full min-w-0 items-start" ref={track(`sessions:${row.id}:action`)}>
                      <Button accessibilityLabel={`${t("task.open")} ${row.id}`} onPress={() => openWorkspaceTask(row.projectId, row.id)} class={`${button} items-center`}>
                        <Text class="line-clamp-1 text-xs text-primary">{t("task.open")}</Text>
                      </Button>
                    </View>
                  );
                }
                const val = cell.text;
                return (
                  <View class="w-full min-w-0" tooltip={val === "" ? undefined : fullTip(val)} ref={track(`sessions:${row.id}:${cell.key}`)}>
                    <Text class="line-clamp-1 min-w-0 text-sm text-foreground">{val}</Text>
                  </View>
                );
              }}
            />
          </View>
        )}
        </View>
        {workspaceSessions().length ? null : (
          <View class="border-t border-border/60 px-4 py-3">
            <Note text={t("common.noResults")} />
          </View>
        )}
      </SectionCard>
    </View>}
  </View>;
}
