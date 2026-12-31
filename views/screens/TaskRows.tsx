import { signal, Text, View, type JSX, type ViewRef } from "nsh";
import {
  Button,
  DataTable,
  HoverCard,
  type DataTableCell,
  type DataTableColumn,
  type DataTableHeaderCell,
  type DataTableSort,
} from "nsh/base";
import { GLYPH_SIZE, Glyph } from "../glyph";
import { fmtCost, fmtDate, fmtTokens, fmtWhen } from "../format";
import { centerWidth } from "../panels";
import { isTurning } from "../chat";
import { openTaskCreate, openTaskEdit, openTaskView, projectTasks, selectTask, selectedProjectId, selectedTaskId, t } from "../store";
import { setTaskFlag } from "../task-actions";
import { canDeleteTask, requestDelete, taskBusy } from "../taskview";
import type { Task } from "../types";
import { stateLabel, taskName } from "./labels";
import { SearchField, SegmentedChoice } from "../ui/inputs";
import { HintBox, IconButton, fullTip, measureViews, round, Tip } from "../ui/kit";
import { EmptyState, StateBadge } from "../ui/surfaces";

/**
 * The width that changes the table: with room for the full table the four columns show; below it
 * the row stacks its task over a metadata line, so the name, the state, the cost and the updated
 * time all stay on screen and nothing is cut. The breakpoint follows the columns' own content
 * boxes (task 132, state 240, cost 136, updated 160, actions 200, plus the row padding and the
 * header slack): 960 px keeps every localized header and state badge whole.
 */
const TABLE_FULL = 960;

type TableMode = "full" | "stacked";
const tableMode = (): TableMode => (centerWidth() < TABLE_FULL ? "stacked" : "full");

/** The padding and gap every row of the table shares with its header. */
const ROW = "flex-row items-center gap-2 text-xs";
const TASK_TITLE = "line-clamp-2 min-w-0 max-w-[12rem] 2xl:max-w-[28rem] text-xs font-medium leading-4 hover:text-primary";
const PROJECT_TASK_TITLE = "line-clamp-2 min-w-0 text-xs font-medium leading-4 hover:text-primary";
const TASK_HEADING = "whitespace-nowrap text-xs font-medium uppercase tracking-wider text-muted-foreground";

/** The cells a test measures, by `header:<column>` and `<task id>:<column>`; filled by `ref`. */
export const columnViews: Record<string, ViewRef> = {};

const hasMarks = (task: Task): boolean => task.inWork || task.pinned || task.archived;

/** The row's price: known amounts as `fmtUsd`, unpriced tasks as the localized unknown state. */
const costLabel = (task: Task): string => fmtCost(task.costUsd, task.costKnown, t("task.costUnknown"));

/** The marks the legacy sidebar puts beside a task's name: in work, pinned, archived. */
function Marks(props: { task: Task }) {
  return (
    <View class="shrink-0 flex-row items-center gap-1">
      {props.task.inWork ? (
        <View accessibilityLabel="mark in-work" tooltip={<HintBox text={t("task.inWork")} />}>
          <Glyph name="ListTodo" size={GLYPH_SIZE.mark} tone="primary" />
        </View>
      ) : null}
      {props.task.pinned ? (
        <View accessibilityLabel="mark pinned" tooltip={<HintBox text={t("task.pinned")} />}>
          <Glyph name="Pin" size={GLYPH_SIZE.mark} tone="primary" />
        </View>
      ) : null}
      {props.task.archived ? (
        <View accessibilityLabel="mark archived" tooltip={<HintBox text={t("task.archived")} />}>
          <Glyph name="Archive" size={GLYPH_SIZE.mark} tone="neutral" />
        </View>
      ) : null}
    </View>
  );
}

/** The label before a stacked value: the column's own word, small and quiet. */
const META_LABEL = "text-xs font-medium uppercase tracking-wider text-muted-foreground";

/** The stacked row's second line: state, cost and updated, each with its column's word. */
function MetaContent(props: { task: Task }) {
  const track = measureViews(columnViews);
  return (
    <View class="min-w-0 w-full flex-row flex-wrap items-center gap-x-4 gap-y-1" accessibilityLabel={`task meta ${props.task.id}`}>
      <View class="shrink-0 flex-row items-center gap-1.5" ref={track(`${props.task.id}:state`)}>
        <Text class={META_LABEL}>{t("pixelvibing.state")}</Text>
        <StateBadge state={props.task.state} text={stateLabel(props.task.state)} label={`state ${props.task.state}`} measure={track(`${props.task.id}:state-badge`)} />
      </View>
      <View class="shrink-0 flex-row items-center gap-1.5" ref={track(`${props.task.id}:cost`)}>
        <Text class={META_LABEL}>{t("task.cost", "taskList")}</Text>
        <Text class="font-mono text-xs tabular-nums text-foreground">{costLabel(props.task)}</Text>
      </View>
      <View class="shrink-0 flex-row items-center gap-1.5" ref={track(`${props.task.id}:updated`)}>
        <Text class={META_LABEL}>{t("settings.updated")}</Text>
        <Text class="font-mono text-xs tabular-nums text-muted-foreground">{fmtWhen(props.task.updatedAt, t)}</Text>
      </View>
    </View>
  );
}

/** The task's name and marks, the name cut to two lines with the full one in a tooltip. */
function TitleContent(props: { task: Task; titleClass?: string }) {
  const track = measureViews(columnViews);
  const task = () => props.task;
  return (
    <View class="min-w-0 flex-1 flex-row items-center gap-2" tooltip={fullTip(taskName(task()))}>
      <Text class={`${props.titleClass ?? TASK_TITLE} shrink text-foreground`} ref={track(`${task().id}:title`)}>{taskName(task())}</Text>
      {hasMarks(task()) ? <Marks task={task()} /> : null}
    </View>
  );
}

/** Hover preview card showing full title, request summary, state and cost without cluttering rows. */
function TaskHoverPreview(props: { task: Task; trigger: JSX.Element }) {
  const task = () => props.task;
  return (
    <HoverCard
      openDelay={600}
      closeDelay={200}
      placement="bottom"
      align="start"
      popupClass={`w-80 border border-border bg-popover p-3 shadow-md ${round("card")}`}
      trigger={props.trigger}
    >
      <View class="gap-2">
        <View class="flex-row items-start justify-between gap-2">
          <Text class="min-w-0 flex-1 text-xs font-semibold leading-snug text-popover-foreground">{taskName(task())}</Text>
          <StateBadge state={task().state} text={stateLabel(task().state)} />
        </View>
        {task().request !== "" ? (
          <Text class="line-clamp-3 text-xs leading-relaxed text-muted-foreground">{task().request}</Text>
        ) : null}
        <View class="flex-row items-center justify-between gap-2 border-t border-border/60 pt-1.5">
          <Text class="text-xs tabular-nums text-foreground">{costLabel(task())}</Text>
          <Text class="text-xs text-muted-foreground">{fmtWhen(task().updatedAt, t)}</Text>
        </View>
      </View>
    </HoverCard>
  );
}

/** What a row of the Tasks screen offers beside its name: open, edit, pin, archive. */
function RowActions(props: { task: Task }) {
  const task = () => props.task;
  return (
    <>
      <IconButton icon="ExternalLink" label={`open-task ${task().id}`} hint={t("task.open", "taskList")} tone="primary" size={GLYPH_SIZE.action} onPress={() => openTaskView(task().id)} />
      <IconButton
        icon="Pencil"
        label={`edit-task ${task().id}`}
        hint={t("asset.category.edit")}
        size={GLYPH_SIZE.action}
        onPress={() => {
          selectTask(task().id);
          openTaskEdit(task().id);
        }}
      />
      <IconButton
        icon={task().pinned ? "PinOff" : "Pin"}
        label={`pin-row ${task().id}`}
        hint={task().pinned ? t("task.unpin") : t("task.pin")}
        tone={task().pinned ? "primary" : "neutral"}
        size={GLYPH_SIZE.action}
        onPress={() => setTaskFlag(task(), "pinned")}
      />
      <IconButton
        icon={task().archived ? "ArchiveRestore" : "Archive"}
        label={`archive-row ${task().id}`}
        hint={task().archived ? t("task.unarchive") : t("task.archive")}
        tone={task().archived ? "primary" : "neutral"}
        size={GLYPH_SIZE.action}
        onPress={() => setTaskFlag(task(), "archived")}
      />
      <IconButton
        icon="Trash2"
        label={`delete-row ${task().id}`}
        hint={t("task.delete")}
        tone="destructive"
        size={GLYPH_SIZE.action}
        disabled={!canDeleteTask(task().state, isTurning(task().id)) || taskBusy() !== null}
        onPress={() => requestDelete(task().id)}
      />
    </>
  );
}

/** The empty table: with a project, the legacy line and the way to start one; without, the way to a project. */
function Empty() {
  return (
    <View class="p-4">
      {projectTasks().length > 0 ? (
        <EmptyState icon="Search" text={t("nav.noResults")} label="tasks-no-match" />
      ) : (
        <EmptyState
          icon="ListTodo"
          text={t("nav.noTasks", "taskList")}
          label="tasks-empty"
          action={
            selectedProjectId() === null
              ? undefined
              : { label: t("project.newTask"), icon: "Plus", accessibilityLabel: "tasks-empty-new", onPress: () => openTaskCreate(selectedProjectId()!) }
          }
        />
      )}
    </View>
  );
}

const ACTIVE_STATES = new Set(["pending", "running", "waiting", "awaiting-user"]);
const tasksSearch = signal("");
const tasksFilter = signal<"all" | "active" | "done" | "failed">("all");
const tasksSort = signal<DataTableSort | null>(null);

function filteredTaskRows(): Task[] {
  const q = tasksSearch().trim().toLowerCase();
  const filter = tasksFilter();
  const list = projectTasks();
  if (q === "" && filter === "all") return list;
  return list.filter((task) => {
    if (filter === "active" && !ACTIVE_STATES.has(task.state)) return false;
    if (filter === "done" && task.state !== "done") return false;
    if (filter === "failed" && task.state !== "failed") return false;
    if (q === "") return true;
    return taskName(task).toLowerCase().includes(q) || stateLabel(task.state).toLowerCase().includes(q);
  });
}

function sortValue(task: Task, key: string): string | number {
  if (key === "task") return taskName(task).toLowerCase();
  if (key === "state") return stateLabel(task.state).toLowerCase();
  if (key === "cost") return task.costUsd;
  if (key === "updated") return task.updatedAt;
  return 0;
}

function sortedRows(rows: Task[]): Task[] {
  const sort = tasksSort();
  if (sort === null) return rows;
  const sign = sort.direction === "descending" ? -1 : 1;
  return [...rows].sort((a, b) => {
    const av = sortValue(a, sort.key);
    const bv = sortValue(b, sort.key);
    if (typeof av === "number" && typeof bv === "number") return sign * (av - bv);
    return sign * String(av).localeCompare(String(bv));
  });
}

function SortHeader(props: { cell: DataTableHeaderCell; end?: boolean }) {
  const track = measureViews(columnViews);
  return (
    <View ref={track(`header:${props.cell.key}`)} tooltip={fullTip(props.cell.title)} accessibilityLabel="tasks-header" class={`min-w-0 w-full flex-row items-center gap-1 ${props.end === true ? "justify-end" : "justify-start"}`}>
      <Text ref={track(`header-text:${props.cell.key}`)} class={`${TASK_HEADING} ${props.end === true ? "text-end" : "text-start"}`}>{props.cell.title}</Text>
      {props.cell.sort === "ascending" ? <Glyph name="ChevronUp" size={GLYPH_SIZE.badge} tone="primary" /> : props.cell.sort === "descending" ? <Glyph name="ChevronDown" size={GLYPH_SIZE.badge} tone="primary" /> : null}
    </View>
  );
}

function StackedHeader() {
  const track = measureViews(columnViews);
  return (
    <View ref={track("stacked-header")} accessibilityLabel="tasks-header" class="min-w-0 w-full flex-row flex-wrap items-center gap-x-4 gap-y-1">
      <Text class={TASK_HEADING} ref={track("stacked-header:task")}>{t("tui.layer.task")}</Text>
      <Text class={TASK_HEADING} ref={track("stacked-header:state")}>{t("pixelvibing.state")}</Text>
      <Text class={TASK_HEADING} ref={track("stacked-header:cost")}>{t("task.cost", "taskList")}</Text>
      <Text class={TASK_HEADING} ref={track("stacked-header:updated")}>{t("settings.updated")}</Text>
    </View>
  );
}

function taskColumns(actionColumn: boolean): DataTableColumn[] {
  return [
    { key: "task", title: t("tui.layer.task"), grow: 1, minWidth: 132, sortable: true },
    { key: "state", title: t("pixelvibing.state"), width: 240, sortable: true, selectable: false },
    { key: "cost", title: t("task.cost", "taskList"), width: 136, align: "end", sortable: true },
    { key: "updated", title: t("settings.updated"), width: 160, align: "end", sortable: true },
    ...(actionColumn ? [{ key: "actions", title: "", width: 200, sortable: false, selectable: false }] : []),
  ];
}

function tableClasses(stacked: boolean, roomy: boolean) {
  return {
    root: `w-full max-w-5xl min-h-0 flex-1 flex-col`,
    header: `border-b border-border/70 bg-muted/25`,
    headerCell: roomy ? "px-4 py-2.5" : "px-3 py-2",
    row: `${stacked ? "" : "border-b border-border/50"} hover:bg-accent/40 ${roomy ? "" : ""}`,
    rowSelected: "bg-accent",
    cell: stacked ? "px-3 py-2" : `${ROW} ${roomy ? "px-4 py-2.5" : "px-3 py-2"}`,
  };
}

/**
 * The table of the Tasks screen, over native `DataTable` (row press, sort, selection and cells
 * drawn by the app) capped to `max-w-5xl` so wide screens never create vast empty whitespace.
 */
export function TaskTable() {
  const track = measureViews(columnViews);
  const rows = (): Task[] => sortedRows(filteredTaskRows());
  const selectedIndex = (): number | null => {
    const index = rows().findIndex((task) => task.id === selectedTaskId());
    return index >= 0 ? index : null;
  };
  const stacked = (): boolean => tableMode() === "stacked";
  const columns = (): DataTableColumn[] =>
    stacked() ? [{ key: "task", title: t("tui.layer.task"), grow: 1, minWidth: 132, sortable: false }] : taskColumns(true);
  const cells = (cell: DataTableCell) => {
    const task = rows()[cell.row];
    if (task === undefined) return <Text class="text-xs text-muted-foreground">{cell.text}</Text>;
    if (stacked()) {
      return (
        <View ref={track(`${task.id}:task`)} class="min-w-0 w-full flex-col gap-1" accessibilityLabel={`task ${task.title}`}>
          <View class="min-w-0 w-full flex-row items-center gap-2">
            <TitleContent task={task} />
            <View class="shrink-0 flex-row items-center justify-end">
              <RowActions task={task} />
            </View>
          </View>
          <MetaContent task={task} />
        </View>
      );
    }
    if (cell.key === "task") {
      const trigger = (
        <View ref={track(`${task.id}:task`)} class="min-w-0 w-full flex-row items-center gap-2" accessibilityLabel={`task ${task.title}`}>
          <TitleContent task={task} />
        </View>
      );
      return <TaskHoverPreview task={task} trigger={trigger} />;
    }
    if (cell.key === "state") {
      return (
        <View ref={track(`${task.id}:state`)} class="min-w-0 w-full flex-row items-center">
          <Tip tip={fullTip(stateLabel(task.state))} class="min-w-0 shrink-0">
            <StateBadge state={task.state} text={stateLabel(task.state)} label={`state ${task.state}`} measure={track(`${task.id}:state-badge`)} />
          </Tip>
        </View>
      );
    }
    if (cell.key === "cost") {
      return (
        <View ref={track(`${task.id}:cost`)} class="min-w-0 w-full">
          <Tip tip={fullTip(`${costLabel(task)} · ${fmtTokens(task.tokensIn)} → ${fmtTokens(task.tokensOut)}`)} class="w-full">
            <Text class="line-clamp-1 text-end font-mono text-xs tabular-nums text-foreground">{costLabel(task)}</Text>
          </Tip>
        </View>
      );
    }
    if (cell.key === "updated") {
      return (
        <View ref={track(`${task.id}:updated`)} class="min-w-0 w-full">
          <Tip tip={fullTip(fmtDate(task.updatedAt))} class="w-full">
            <Text class="line-clamp-1 text-end font-mono text-xs tabular-nums text-muted-foreground">{fmtWhen(task.updatedAt, t)}</Text>
          </Tip>
        </View>
      );
    }
    return (
      <View ref={track(`${task.id}:actions`)} class="w-full min-w-0 flex-row items-center justify-end gap-1">
        <RowActions task={task} />
      </View>
    );
  };
  return (
    <View class="min-h-0 flex-1" accessibilityLabel="tasks-table-frame">
      {projectTasks().length > 0 ? (
        <View class="w-full max-w-5xl shrink-0 flex-row flex-wrap items-center justify-between gap-2 border-b border-border/60 px-3 py-2.5">
          <SearchField
            label={t("common.search")}
            value={tasksSearch()}
            onChange={(value) => tasksSearch.set(value)}
            placeholder={t("common.search")}
            class="min-w-44 max-w-xs flex-1"
          />
          <SegmentedChoice
            field="tasks-filter"
            small
            value={tasksFilter()}
            options={[
              { value: "all", label: t("examples.all") },
              { value: "active", label: t("task.inWork") },
              { value: "done", label: t("state.done") },
              { value: "failed", label: t("state.failed") },
            ]}
            onChange={(value) => tasksFilter.set(value as "all" | "active" | "done" | "failed")}
          />
        </View>
      ) : null}
      <DataTable<Task>
        accessibilityLabel={stacked() ? "tasks-table-stacked" : "tasks-table"}
        class="w-full max-w-5xl min-h-0 flex-1"
        columns={columns()}
        data={rows()}
        sort={stacked() ? null : tasksSort()}
        onSortChange={(event) => tasksSort.set(event.sort)}
        selection={selectedIndex() === null ? null : { row: selectedIndex() }}
        onSelectionChange={(event) => {
          const row = event.selection?.row;
          if (typeof row === "number") {
            const task = rows()[row];
            if (task !== undefined) selectTask(task.id);
          }
        }}
        onRowPress={(event) => {
          const task = rows()[event.row];
          if (task !== undefined) selectTask(task.id);
        }}
        onRowActivate={(event) => {
          const task = rows()[event.row];
          if (task !== undefined) openTaskView(task.id);
        }}
        rowHeight={stacked() ? 72 : 36}
        headerHeight={32}
        rowClasses={rows().map((task) => (task.archived ? "opacity-60" : ""))}
        rowHeader={false}
        selectOnModifierPress={false}
        resizableColumns={false}
        movableColumns={false}
        classes={tableClasses(stacked(), false)}
        renderHeaderCell={(cell) => (stacked() ? <StackedHeader /> : <SortHeader cell={cell} end={cell.key === "cost" || cell.key === "updated"} />)}
        renderCell={cells}
        empty={<Empty />}
      />
    </View>
  );
}

/**
 * The project page's task table, over the same native `DataTable` (read-only rows, the title
 * button and `<HoverCard>` preview kept, and `columnViews` measured as before).
 */
export function TaskRowsCompact() {
  const track = measureViews(columnViews);
  const rows = (): Task[] => projectTasks();
  const stacked = (): boolean => tableMode() === "stacked";
  const rowHeight = (): number => (stacked() ? 72 : 36);
  const columns = (): DataTableColumn[] =>
    stacked() ? [{ key: "task", title: t("tui.layer.task"), grow: 1, minWidth: 132, sortable: false }] : taskColumns(false);
  const title = (task: Task) => (
    <Tip tip={fullTip(taskName(task))} class="min-w-0 flex-1">
      <Button
        accessibilityLabel={`open-task ${task.id}`}
        onPress={() => openTaskView(task.id)}
        class="min-w-0 max-w-full self-start hover:text-primary focus:ring-2 focus:ring-ring/30"
      >
        <Text class={`${PROJECT_TASK_TITLE} text-start text-foreground`} ref={track(`${task.id}:title`)}>{taskName(task)}</Text>
      </Button>
    </Tip>
  );
  const cells = (cell: DataTableCell) => {
    const task = rows()[cell.row];
    if (task === undefined) return <Text class="text-xs text-muted-foreground">{cell.text}</Text>;
    if (stacked()) {
      return (
        <View ref={track(`${task.id}:task`)} class="min-w-0 w-full flex-col gap-1" accessibilityLabel={`task ${task.title}`}>
          <View class="min-w-0 w-full flex-row items-center gap-2">
            {title(task)}
            {hasMarks(task) ? <Marks task={task} /> : null}
          </View>
          <MetaContent task={task} />
        </View>
      );
    }
    if (cell.key === "task") {
      const trigger = (
        <View ref={track(`${task.id}:task`)} class="min-w-0 w-full flex-row items-center gap-2">
          {title(task)}
          {hasMarks(task) ? <Marks task={task} /> : null}
        </View>
      );
      return <TaskHoverPreview task={task} trigger={trigger} />;
    }
    if (cell.key === "state") {
      return (
        <View ref={track(`${task.id}:state`)} class="min-w-0 w-full flex-row items-center">
          <Tip tip={fullTip(stateLabel(task.state))} class="min-w-0 shrink-0">
            <StateBadge state={task.state} text={stateLabel(task.state)} label={`state ${task.state}`} measure={track(`${task.id}:state-badge`)} />
          </Tip>
        </View>
      );
    }
    if (cell.key === "cost") {
      return (
        <View ref={track(`${task.id}:cost`)} class="min-w-0 w-full">
          <Tip tip={fullTip(`${costLabel(task)} · ${fmtTokens(task.tokensIn)} → ${fmtTokens(task.tokensOut)}`)} class="w-full">
            <Text class="line-clamp-1 text-end font-mono text-xs tabular-nums text-foreground">{costLabel(task)}</Text>
          </Tip>
        </View>
      );
    }
    return (
      <View ref={track(`${task.id}:updated`)} class="min-w-0 w-full">
        <Tip tip={fullTip(fmtDate(task.updatedAt))} class="w-full">
          <Text class="line-clamp-1 text-end font-mono text-xs tabular-nums text-muted-foreground">{fmtWhen(task.updatedAt, t)}</Text>
        </Tip>
      </View>
    );
  };
  return (
    <View class={`min-w-0 overflow-hidden border border-border/70 bg-card/70 ${round("surface")}`} accessibilityLabel="project-tasks-frame">
      <DataTable<Task>
        accessibilityLabel="project-tasks-table"
        class="w-full"
        style={{ height: 32 + rows().length * rowHeight() }}
        columns={columns()}
        data={rows()}
        rowHeight={rowHeight()}
        headerHeight={32}
        rowSelectable={false}
        columnSelectable={false}
        rowHeader={false}
        resizableColumns={false}
        movableColumns={false}
        rowClasses={rows().map((task) => (task.archived ? "opacity-60" : ""))}
        classes={tableClasses(stacked(), true)}
        renderHeaderCell={(cell) => (stacked() ? <StackedHeader /> : <SortHeader cell={cell} end={cell.key === "cost" || cell.key === "updated"} />)}
        renderCell={cells}
      />
    </View>
  );
}
