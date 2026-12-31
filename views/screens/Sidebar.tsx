import { Clipboard, computed, effect, keymap, Text, View, cleanup, signal, type GestureResponderEvent, type InputRef } from "nsh";
import { Button, ContextMenu, Input, MenuItem, MenuSeparator, Tree, type TreeEntry, type TreeItem } from "nsh/base";
import { cancelChat, isTurning } from "../chat";
import { canDeleteTask, requestDelete, runTaskAction, taskBusy } from "../taskview";
import { openPath } from "../fsopen";
import { requestProjectDelete } from "../projectview";
import { GLYPH_SIZE, Glyph, StateGlyph } from "../glyph";
import type { IconName } from "../icons";
import { DISABLED, FOCUS, fmt, HintBox, IconButton, round, scopedFit, Tip } from "../ui/kit";
import { SearchField } from "../ui/inputs";
import { EmptyState } from "../ui/surfaces";
import { openProjectIdentity, ProjectIdentityMark } from "../ui/project-identity";
import { dragTargetIndex, moveProjectBy, moveProjectTo, projectRowCenters, PROJECT_ROW_GAP } from "../project-order";
import {
  aboutTab,
  animated,
  closeTaskTab,
  form,
  go,
  openProjectCreate,
  openProjectEdit,
  openStudio,
  openTaskCreate,
  openTaskView,
  renamingTask,
  notice,
  reorderProjects,
  screen,
  selectProject,
  selectedProjectId,
  selectedTaskId,
  settingsSection,
  snapshot as state,
  t,
  taskTabs,
  updateAvailable,
} from "../store";
import { layout, toggleLeft } from "../layout";
import { renameTask, setTaskFlag } from "../task-actions";
import type { Task } from "../types";

// The revision alone does not change the rows of the sidebar tree.
const projectsData = computed(() => state().projects);
const tasksData = computed(() => state().tasks);
const snapshot = () => ({ projects: projectsData(), tasks: tasksData() });

const collapsed = computed(() => layout().leftCollapsed);
const search = signal("");
const showArchived = signal(false);
/** Per-project fold. A project the person never touched is open only while it is the selected one. */
const folded = signal<Record<string, boolean>>({});

// ---- Project drag reorder --------------------------------------------------------------------
//
// Rows report their height with `onLayout`; the visible grip handle owns the responder from the
// first press (`onStartShouldSetResponder`), so no Button, Tree row or ContextMenu steals the
// gesture. `pageY` is in the window, reliable on desktop and macOS; the destination comes from
// the row centres and is drawn as a line.

const DRAG_THRESHOLD = 4;
const DRAG_CLICK_GUARD_MS = 250;
const projectRowHeights: Record<string, number> = {};
const dragActive = signal(false);
const dragId = signal<string | null>(null);
const dragFrom = signal<number | null>(null);
const dragTarget = signal<number | null>(null);
const dragDelta = signal(0);
let dragStartY = 0;
let dragLastY = 0;
let lastProjectDragAt = 0;

/** The pointer Y of a responder event: `GestureResponderEvent` extends `TouchPoint`, with a fallback to `nativeEvent`. */
function pageYOf(event: GestureResponderEvent): number {
  const native = event.nativeEvent;
  const value = typeof event.pageY === "number" && Number.isFinite(event.pageY)
    ? event.pageY
    : native !== undefined && native !== null && typeof native.pageY === "number" && Number.isFinite(native.pageY)
      ? native.pageY
      : 0;
  return value;
}

const projectIds = (): string[] => state().projects.map((project) => project.id);
const projectCenters = (ids: readonly string[]): number[] =>
  projectRowCenters(ids.map((id) => projectRowHeights[id] ?? 0), PROJECT_ROW_GAP);

function resetProjectDrag(): void {
  dragActive.set(false);
  dragId.set(null);
  dragFrom.set(null);
  dragTarget.set(null);
  dragDelta.set(0);
  dragStartY = 0;
  dragLastY = 0;
}

export function cancelProjectDrag(): void {
  if (dragActive()) lastProjectDragAt = Date.now();
  resetProjectDrag();
}

function moveProject(id: string, delta: number): void {
  const next = moveProjectBy(projectIds(), id, delta);
  if (next !== null) reorderProjects(next);
}
/** The search field of the open sidebar, so the rail's search button can open the sidebar on it (the legacy focuses it). */
let searchInput: InputRef | undefined;

/** Ctrl/Cmd+K: opens the left sidebar if folded and focuses the search field. */
export function focusSidebarSearch(): void {
  const wasCollapsed = layout().leftCollapsed;
  if (wasCollapsed) toggleLeft();
  setTimeout(() => {
    try {
      searchInput?.focus();
    } catch {
      // Field not mounted yet
    }
  }, wasCollapsed ? 40 : 0);
}

const taskName = (task: Task): string => task.title || task.request.split("\n")[0].slice(0, 80) || task.id;
const query = (): string => search().trim().toLowerCase();
/** The menu of a task and of the sidebar share one item look, as the legacy's `ContextMenu.Item`. */
const menuItemClass = (): string => `flex flex-row items-center gap-2 px-2 py-1.5 text-xs text-foreground hover:bg-accent focus:bg-accent ${animated() ? "transition-colors" : ""} ${round("control")}`;
const MENU_POPUP = `z-50 min-w-44 border border-border bg-popover p-1 text-popover-foreground shadow-md ${round("card")}`;
const LIVE_TASK_STATES = new Set(["pending", "running", "waiting", "awaiting-user"]);

/** Pinned first, archived last: the legacy sort. */
function ownTasks(projectId: string, projectMatches: boolean): Task[] {
  const q = query();
  return snapshot()
    .tasks.filter((task) => task.projectId === projectId)
    .filter((task) => (showArchived() || !task.archived) && (projectMatches || taskName(task).toLowerCase().includes(q)))
    .sort((a, b) => Number(b.pinned) - Number(a.pinned) || Number(a.archived) - Number(b.archived));
}

function openProject(id: string): void {
  selectProject(id);
  go("projects");
}

/** The IDE nav row: active 2px primary rail + subtle tint, muted at rest. */
function NavRow(props: { icon: IconName; label: string; active: boolean; onPress: () => void }) {
  return (
    <Button
      accessibilityLabel={props.label}
      selected={props.active}
      onPress={props.onPress}
      class={`relative h-8 w-full min-w-0 flex-row items-center gap-2 px-2 ${props.active ? "bg-primary/10 hover:bg-accent/60 active:bg-accent/80" : "hover:bg-accent active:bg-accent/80"} ${animated() ? "transition-colors" : ""} ${round("control")} ${FOCUS} ${DISABLED}`}
    >
      <View class={`h-4 w-[2px] shrink-0 rounded-full ${props.active ? "bg-primary" : "bg-transparent"}`} />
      <Glyph name={props.icon} size={GLYPH_SIZE.nav} tone={props.active ? "primary" : "neutral"} />
      <Text class={`min-w-0 flex-1 truncate text-sm ${props.active ? "font-medium text-primary" : "text-muted-foreground"}`}>{props.label}</Text>
    </Button>
  );
}

/**
 * The actions of a sidebar task in its right-click menu.
 *
 * NSH's `MenuItemProps` (`views/.nsh/types/nsh/base.d.ts`) activates a drawn item through
 * `onSelect` (and closes the menu by default); `ContextMenu`'s own `onSelect` only reports the
 * system menu on iOS. Every action runs through `run` so a controlled caller closes at once.
 */
function TaskMenuItems(props: { task: Task; name: string; start: () => void; close?: () => void }) {
  const task = () => props.task;
  const name = () => props.name;
  const start = (): void => props.start();
  const close = (): void => props.close?.();
  const run = (action: () => void): void => {
    close();
    action();
  };
  const turning = (): boolean => isTurning(task().id);
  const live = (): boolean => LIVE_TASK_STATES.has(task().state);
  const cancel = (): void => {
    if (turning()) cancelChat(task().id);
    else runTaskAction("cancel", task().id);
  };
  const copyName = (): void => {
    void Clipboard.writeText(name())
      .then((result) => {
        if (result === "failed") notice.set({ text: t("work.error") });
        else notice.set({ text: t("notes.copied") });
      })
      .catch((error) => {
        notice.set({ text: error instanceof Error && error.message !== "" ? error.message : t("work.error") });
      });
  };
  return (
    <>
      <MenuItem
        accessibilityLabel={`task-menu-open ${task().id}`}
        onSelect={() => run(() => openTaskView(task().id))}
        class={menuItemClass()}
      >
        <Glyph name="ExternalLink" size={GLYPH_SIZE.badge} tone="neutral" />
        <Text class="text-xs text-foreground">{t("task.open")}</Text>
      </MenuItem>
      {taskTabs().includes(task().id) ? (
        <MenuItem
          accessibilityLabel={`task-menu-close-tab ${task().id}`}
          onSelect={() => run(() => closeTaskTab(task().id))}
          class={menuItemClass()}
        >
          <Glyph name="X" size={GLYPH_SIZE.badge} tone="neutral" />
          <Text class="text-xs text-foreground">{t("panel.closeTab")}</Text>
        </MenuItem>
      ) : null}
      <MenuSeparator class="my-1 h-px bg-border" />
      <MenuItem
        accessibilityLabel={`task-menu-rename ${task().id}`}
        onSelect={() => run(start)}
        class={menuItemClass()}
      >
        <Glyph name="Pencil" size={GLYPH_SIZE.badge} tone="neutral" />
        <Text class="text-xs text-foreground">{t("task.rename")}</Text>
      </MenuItem>
      <MenuItem
        accessibilityLabel={`task-menu-copy-name ${task().id}`}
        onSelect={() => run(copyName)}
        class={menuItemClass()}
      >
        <Glyph name="Copy" size={GLYPH_SIZE.badge} tone="neutral" />
        <Text class="text-xs text-foreground">{t("task.copyName")}</Text>
      </MenuItem>
      <MenuItem
        accessibilityLabel={`task-menu-pin ${task().id}`}
        onSelect={() => run(() => setTaskFlag(task(), "pinned"))}
        class={menuItemClass()}
      >
        <Glyph name={task().pinned ? "PinOff" : "Pin"} size={GLYPH_SIZE.badge} tone={task().pinned ? "primary" : "neutral"} />
        <Text class="text-xs text-foreground">{task().pinned ? t("task.unpin") : t("task.pin")}</Text>
      </MenuItem>
      <MenuItem
        accessibilityLabel={`task-menu-archive ${task().id}`}
        onSelect={() => run(() => setTaskFlag(task(), "archived"))}
        class={menuItemClass()}
      >
        <Glyph name={task().archived ? "ArchiveRestore" : "Archive"} size={GLYPH_SIZE.badge} tone={task().archived ? "primary" : "neutral"} />
        <Text class="text-xs text-foreground">{task().archived ? t("task.unarchive") : t("task.archive")}</Text>
      </MenuItem>
      <MenuItem
        accessibilityLabel={`task-menu-track ${task().id}`}
        onSelect={() => run(() => setTaskFlag(task(), "inWork"))}
        class={menuItemClass()}
      >
        <Glyph name={task().inWork ? "Check" : "Target"} size={GLYPH_SIZE.badge} tone="neutral" />
        <Text class="text-xs text-foreground">{task().inWork ? t("task.markDone") : t("task.track")}</Text>
      </MenuItem>
      {live() ? (
        <MenuItem
          accessibilityLabel={`task-menu-cancel ${task().id}`}
          destructive
          disabled={!turning() && taskBusy() !== null}
          onSelect={() => run(cancel)}
          class={`${menuItemClass()} text-destructive hover:bg-destructive/10 ${DISABLED}`}
        >
          <Glyph name="CircleStop" size={GLYPH_SIZE.badge} tone="destructive" />
          <Text class="text-xs text-destructive">{t("task.cancel")}</Text>
        </MenuItem>
      ) : null}
      <MenuSeparator class="my-1 h-px bg-border" />
      <MenuItem
        accessibilityLabel={`task-menu-delete ${task().id}`}
        destructive
        disabled={!canDeleteTask(task().state, isTurning(task().id)) || taskBusy() !== null}
        onSelect={() => run(() => requestDelete(task().id))}
        class={`${menuItemClass()} text-destructive hover:bg-destructive/10 ${DISABLED}`}
      >
        <Glyph name="Trash2" size={GLYPH_SIZE.badge} tone="destructive" />
        <Text class="text-xs text-destructive">{t("task.delete")}</Text>
      </MenuItem>
    </>
  );
}

/**
 * One task of the sidebar, as the legacy `SidebarTask`: the full row is a real `<Button>` so left
 * click opens `TaskView` anywhere on the row, its right-click menu keeps every row action, and a
 * visible archive/unarchive button at the trailing edge acts without blocking left clicks.
 */
function TaskRow(props: { task: Task }) {
  const task = () => props.task;
  const active = () => screen() === "task" && selectedTaskId() === task().id;
  const editing = () => renamingTask() === task().id;
  const draft = signal("");
  const name = () => taskName(task());
  const start = (): void => {
    draft.set(name());
    renamingTask.set(task().id);
  };
  const save = (): void => {
    if (renamingTask() !== task().id) return;
    const next = draft().replace(/\s+/g, " ").trim().slice(0, state().choices.limits.title);
    renamingTask.set(null);
    if (next === "" || next === name()) return;
    renameTask(task(), next);
  };
  return (
    <ContextMenu
      disabled={editing()}
      popupClass={MENU_POPUP}
      trigger={
        <View
          accessibilityLabel={`sidebar-task ${task().title}`}
          class={`h-8 w-full flex-row items-center gap-1 px-1 ${active() ? "bg-primary/10" : "hover:bg-accent/50"} ${task().archived ? "opacity-60" : ""} ${round("control")}`}
        >
          {editing() ? (
            <View class="min-w-0 flex-1 flex-row items-center gap-2 px-1">
              <View class={`h-4 w-[2px] shrink-0 rounded-full ${active() ? "bg-primary" : "bg-transparent"}`} />
              <View class={`size-5 shrink-0 items-center justify-center bg-muted/50 ${round("control")}`}>
                <StateGlyph state={task().state} context="row" size={GLYPH_SIZE.badge} />
              </View>
              <Input
                accessibilityLabel={t("task.rename")}
                value={draft()}
                maxLength={state().choices.limits.title}
                autoFocus
                onChange={(e) => draft.set(e.value)}
                onSubmit={save}
                onBlur={save}
                class={`h-7 min-w-0 flex-1 border border-input bg-background px-1 text-xs text-foreground ${FOCUS} ${round("control")}`}
              />
            </View>
          ) : (
            <>
              <Tip tip={<HintBox text={name()} wide />} class="min-w-0 flex-1">
                <Button
                  accessibilityLabel={`open-task ${task().id}`}
                  selected={active()}
                  onPress={() => openTaskView(task().id)}
                  class={`h-8 w-full min-w-0 flex-row items-center gap-2 px-1 text-start ${active() ? "hover:bg-accent/60 active:bg-accent/80" : "hover:bg-accent/70 active:bg-accent/90"} ${animated() ? "transition-colors" : ""} ${round("control")} ${FOCUS} ${DISABLED}`}
                >
                  <View class={`h-4 w-[2px] shrink-0 rounded-full ${active() ? "bg-primary" : "bg-transparent"}`} />
                  <View class={`size-5 shrink-0 items-center justify-center bg-muted/50 ${round("control")}`}>
                    <StateGlyph state={task().state} context="row" size={GLYPH_SIZE.badge} />
                  </View>
                  <Text class={`min-w-0 flex-1 truncate text-xs ${active() ? "font-medium text-primary" : "text-foreground"}`}>{name()}</Text>
                  {task().inWork ? (
                    <View accessibilityLabel={t("task.inWork")} class="size-4 shrink-0 items-center justify-center">
                      <Glyph name="Target" size={GLYPH_SIZE.action} tone="primary" />
                    </View>
                  ) : task().pinned ? (
                    <View class="size-4 shrink-0 items-center justify-center">
                      <Glyph name="Pin" size={GLYPH_SIZE.mark} tone="primary" />
                    </View>
                  ) : task().archived ? (
                    <View class="size-4 shrink-0 items-center justify-center">
                      <Glyph name="Archive" size={GLYPH_SIZE.mark} tone="neutral" />
                    </View>
                  ) : null}
                </Button>
              </Tip>
              <IconButton
                icon={task().archived ? "ArchiveRestore" : "Archive"}
                label={`task-archive ${task().id}`}
                hint={task().archived ? t("task.unarchive") : t("task.archive")}
                disabled={taskBusy() !== null}
                tone={task().archived ? "primary" : "neutral"}
                size={GLYPH_SIZE.action}
                boxClass="size-7 shrink-0"
                onPress={() => setTaskFlag(task(), "archived")}
              />
            </>
          )}
        </View>
      }
    >
      <TaskMenuItems task={task()} name={name()} start={start} />
    </ContextMenu>
  );
}

const PROJECT_PREFIX = "project:";
const TASK_PREFIX = "task:";
const projectNodeId = (id: string): string => `${PROJECT_PREFIX}${id}`;
const taskNodeId = (id: string): string => `${TASK_PREFIX}${id}`;

function projectExpanded(id: string): boolean {
  const project = snapshot().projects.find((p) => p.id === id);
  const matches = query() === "" || (project?.name.toLowerCase().includes(query()) ?? false);
  const own = ownTasks(id, matches);
  if (own.length === 0) return false;
  return query() !== "" ? true : (folded()[id] ?? id === selectedProjectId());
}

function ProjectTreeRow(props: { id: string }) {
  const fit = scopedFit();
  const project = () => snapshot().projects.find((p) => p.id === props.id);
  const fullIndex = () => snapshot().projects.findIndex((p) => p.id === props.id);
  const matches = () => query() === "" || (project()?.name.toLowerCase().includes(query()) ?? false);
  const own = () => ownTasks(props.id, matches());
  const open = () => projectExpanded(props.id);
  const selected = () => screen() === "projects" && selectedProjectId() === props.id;
  const canDrag = () => query() === "" && snapshot().projects.length > 1;
  /** Which other app is running a task of the project, or null when it is free here. */
  const held = (): string | null => {
    const who = project()?.heldBy;
    if (who === undefined || who === null) return null;
    return fmt(t("tui.project.heldBy"), {
      app: who.app === "tui" ? t("tui.project.heldTui") : t("tui.project.heldDesktop"),
      pid: who.pid,
    });
  };
  const root = (): string => project()?.sourceRoot || project()?.folder || "";
  const grantDrag = (pageY: number): void => {
    if (dragActive() || !canDrag()) return;
    const ids = projectIds();
    const from = ids.indexOf(props.id);
    if (from < 0) return;
    dragStartY = pageY;
    dragLastY = pageY;
    dragActive.set(true);
    dragId.set(props.id);
    dragFrom.set(from);
    dragDelta.set(0);
    dragTarget.set(from);
  };
  const moveDrag = (pageY: number): void => {
    if (!dragActive() || dragId() !== props.id) return;
    const from = dragFrom();
    if (from === null) return;
    dragLastY = pageY;
    const ids = projectIds();
    const delta = pageY - dragStartY;
    dragDelta.set(delta);
    dragTarget.set(dragTargetIndex(projectCenters(ids), from, delta));
  };
  const releaseDrag = (pageY: number): void => {
    if (!dragActive() || dragId() !== props.id) {
      resetProjectDrag();
      return;
    }
    const from = dragFrom();
    const ids = projectIds();
    const y = pageY !== 0 ? pageY : dragLastY;
    const delta = y - dragStartY;
    const to = from === null ? null : dragTargetIndex(projectCenters(ids), from, delta);
    if (Math.abs(delta) >= DRAG_THRESHOLD) lastProjectDragAt = Date.now();
    resetProjectDrag();
    if (from !== null && to !== null && to !== from) {
      const next = moveProjectTo(ids, from, to);
      if (next !== null) reorderProjects(next);
    }
  };
  const dragResponder = {
    onResponderTerminationRequest: () => false,
    onResponderGrant: (event: GestureResponderEvent) => grantDrag(pageYOf(event)),
    onResponderMove: (event: GestureResponderEvent) => moveDrag(pageYOf(event)),
    onResponderRelease: (event: GestureResponderEvent) => releaseDrag(pageYOf(event)),
    onResponderTerminate: cancelProjectDrag,
  };
  const indicator = (): "top" | "bottom" | null => {
    if (!dragActive() || dragFrom() === null || dragTarget() === null) return null;
    const from = dragFrom()!;
    const target = dragTarget()!;
    if (target === from) return null;
    const index = fullIndex();
    if (target < from && index === target) return "top";
    if (target > from && index === target) return "bottom";
    return null;
  };
  const dropLine = (where: "top" | "bottom") => (
    <View
      testID="project-drop-indicator"
      class="absolute left-1 right-1 h-0.5 rounded-full bg-primary"
      style={{ ...(where === "top" ? { top: -1 } : { bottom: -1 }), zIndex: 30, pointerEvents: "none" }}
    />
  );
  return (
    <View
      class="relative min-w-0"
      style={{
        opacity: dragId() === props.id ? 0.55 : undefined,
        transform: dragId() === props.id && dragDelta() !== 0 ? `translateY(${dragDelta()}px)` : undefined,
        zIndex: dragId() === props.id ? 20 : undefined,
      }}
      onLayout={(event) => {
        const height = Math.round(event.bounds.size.height);
        if (height > 0) projectRowHeights[props.id] = height;
      }}
    >
      {indicator() === "top" ? dropLine("top") : null}
      <ContextMenu
        popupClass={MENU_POPUP}
        trigger={
          <View
            accessibilityLabel={`sidebar-project ${project()?.name ?? ""}`}
            class={`h-8 w-full min-w-0 flex-row items-center gap-0.5 px-1 ${selected() ? "bg-primary/10" : "hover:bg-accent/50"} ${round("control")}`}
          >
            <View class="w-7 shrink-0 items-center justify-center">
              {own().length > 0 ? (
                <IconButton
                  icon={open() ? "ChevronDown" : "ChevronRight"}
                  label={`${open() ? "collapse" : "expand"} ${project()?.name ?? ""}`}
                  hint={open() ? t("nav.collapse") : t("nav.expand")}
                  color="muted-foreground"
                  size={GLYPH_SIZE.action}
                  onPress={() => folded.set({ ...folded(), [props.id]: !open() })}
                />
              ) : null}
            </View>
            <View class="min-w-0 flex-1">
              <Tip tip={<HintBox text={project()?.name ?? ""} wide />} class="min-w-0 flex-1">
                <Button
                  accessibilityLabel={`project ${project()?.name ?? ""}`}
                  selected={selected()}
                  onPress={() => {
                    if (Date.now() - lastProjectDragAt < DRAG_CLICK_GUARD_MS) return;
                    openProject(props.id);
                  }}
                  class={`h-8 w-full min-w-0 flex-row items-center gap-2 px-1.5 text-start hover:bg-accent/60 active:bg-accent/80 ${animated() ? "transition-colors" : ""} ${round("control")} ${FOCUS} ${DISABLED}`}
                >
                  <ProjectIdentityMark icon={project()?.icon} color={project()?.color} size={GLYPH_SIZE.section} selected={selected()} />
                  <Text class={`min-w-0 flex-1 truncate text-sm ${selected() ? "font-medium text-primary" : "text-foreground"}`} ref={fit(`sidebar:name:${props.id}`)}>{project()?.name ?? ""}</Text>
                </Button>
              </Tip>
            </View>
            {/* A press target of its own: the grip swallows a tap instead of letting the Tree open the project. */}
            <View
              testID={`project-drag-handle ${props.id}`}
              accessibilityLabel={`project-drag-handle ${props.id}`}
              tooltip={<HintBox text={t("sidebar.dragHandle")} />}
              class={`h-7 w-6 shrink-0 items-center justify-center ${canDrag() ? (selected() ? "opacity-100 hover:bg-accent" : "opacity-50 hover:bg-accent hover:opacity-100 active:bg-accent/80") : "opacity-30"} ${animated() ? "transition-opacity" : ""} ${round("control")}`}
              style={{ cursor: canDrag() ? "grab" : "default" }}
              onPress={() => {}}
              onStartShouldSetResponder={() => canDrag()}
              {...dragResponder}
            >
              <Glyph name="GripVertical" size={GLYPH_SIZE.action} tone="neutral" />
            </View>
            {held() === null ? null : (
              <Tip tip={<HintBox text={held() ?? ""} />} class="size-4 shrink-0 items-center justify-center">
                <View accessibilityLabel={held() ?? ""}>
                  <Glyph name="Lock" size={GLYPH_SIZE.mark + 1} tone="neutral" />
                </View>
              </Tip>
            )}
          </View>
        }
      >
        <MenuItem onSelect={() => openProject(props.id)} class={menuItemClass()}>
          <Glyph name="FolderOpen" size={GLYPH_SIZE.badge} tone="neutral" />
          <Text class="text-xs text-foreground">{t("project.open")}</Text>
        </MenuItem>
        <MenuItem
          onSelect={() => {
            selectProject(props.id);
            go("tasks");
            openTaskCreate(props.id);
          }}
          class={menuItemClass()}
        >
          <Glyph name="Plus" size={GLYPH_SIZE.badge} tone="neutral" />
          <Text class="text-xs text-foreground">{t("project.newTask")}</Text>
        </MenuItem>
        <MenuItem
          onSelect={() => {
            openProject(props.id);
            openProjectEdit(props.id);
          }}
          class={menuItemClass()}
        >
          <Glyph name="Pencil" size={GLYPH_SIZE.badge} tone="neutral" />
          <Text class="text-xs text-foreground">{t("asset.category.edit")}</Text>
        </MenuItem>
        <MenuItem
          accessibilityLabel={`project-change-icon ${props.id}`}
          onSelect={() => openProjectIdentity(props.id)}
          class={menuItemClass()}
        >
          <Glyph name="Palette" size={GLYPH_SIZE.badge} tone="neutral" />
          <Text class="text-xs text-foreground">{t("project.changeIcon")}</Text>
        </MenuItem>
        {root() === "" ? null : (
          <MenuItem onSelect={() => openPath("projects", root())} class={menuItemClass()}>
            <Glyph name="FolderOpen" size={GLYPH_SIZE.badge} tone="neutral" />
            <Text class="text-xs text-foreground">{t("common.openFolder")}</Text>
          </MenuItem>
        )}
        <MenuSeparator class="my-1 h-px bg-border" />
        <MenuItem
          accessibilityLabel={`project-move-up ${props.id}`}
          disabled={fullIndex() <= 0}
          onSelect={() => moveProject(props.id, -1)}
          class={`${menuItemClass()} ${DISABLED}`}
        >
          <Glyph name="ChevronUp" size={GLYPH_SIZE.badge} tone="neutral" />
          <Text class="text-xs text-foreground">{t("chain.moveUp")}</Text>
        </MenuItem>
        <MenuItem
          accessibilityLabel={`project-move-down ${props.id}`}
          disabled={fullIndex() < 0 || fullIndex() >= snapshot().projects.length - 1}
          onSelect={() => moveProject(props.id, 1)}
          class={`${menuItemClass()} ${DISABLED}`}
        >
          <Glyph name="ChevronDown" size={GLYPH_SIZE.badge} tone="neutral" />
          <Text class="text-xs text-foreground">{t("chain.moveDown")}</Text>
        </MenuItem>
        <MenuSeparator class="my-1 h-px bg-border" />
        <MenuItem
          destructive
          disabled={held() !== null}
          onSelect={() => requestProjectDelete(props.id)}
          class={`${menuItemClass()} text-destructive hover:bg-destructive/10 ${DISABLED}`}
        >
          <Glyph name="Trash2" size={GLYPH_SIZE.badge} tone="destructive" />
          <Text class="text-xs text-destructive">{t("project.delete")}</Text>
        </MenuItem>
      </ContextMenu>
      {indicator() === "bottom" ? dropLine("bottom") : null}
    </View>
  );
}

function TaskTreeRow(props: { id: string }) {
  const task = () => snapshot().tasks.find((row) => row.id === props.id);
  return (
    <View class="min-w-0 ps-5 border-l border-border/60 ms-3.5">
      {task() === undefined ? null : <TaskRow task={task()!} />}
    </View>
  );
}

/**
 * Collapsed left sidebar: workspace shortcuts (Projects, Studio), New project, Search,
 * and Settings pinned at the footer.
 */
function Strip() {
  const openSearch = (): void => {
    toggleLeft();
    setTimeout(() => searchInput?.focus(), 30);
  };
  return (
    <View
      accessibilityLabel="sidebar-strip"
      class="h-full w-full min-h-0 min-w-0 shrink-0 items-center gap-1 overflow-hidden rounded-(--radius) border border-border/80 bg-card py-2"
    >
      <IconButton icon="PanelLeftOpen" label="sidebar-open" hint={t("title.openLeft")} size={GLYPH_SIZE.nav} onPress={toggleLeft} />
      <View class="my-1 h-px w-5 bg-border" />
      <IconButton icon="Plus" label={t("nav.newProject")} hint={t("nav.newProject")} size={GLYPH_SIZE.nav} onPress={() => { go("projects"); openProjectCreate(); }} />
      <IconButton icon="FolderKanban" label={t("nav.projects")} hint={t("nav.projects")} size={GLYPH_SIZE.nav} color={screen() === "projects" || screen() === "tasks" || screen() === "task" ? "primary" : "muted-foreground"} onPress={() => go("projects")} />
      <IconButton icon="Sparkles" label={t("ux.v2.nav.studio")} hint={t("ux.v2.nav.studio")} size={GLYPH_SIZE.nav} color={screen() === "studio" || screen() === "explore" ? "primary" : "muted-foreground"} onPress={() => openStudio()} />
      <View class="my-1 h-px w-5 bg-border" />
      <IconButton icon="Search" label="sidebar-search-open" hint={t("nav.search")} size={GLYPH_SIZE.nav} onPress={openSearch} />
      <View class="mt-auto w-full items-center gap-1 border-t border-border/80 pt-2">
        {updateAvailable() ? (
          <IconButton
            icon="Download"
            label="update-available"
            hint={t("settings.updates")}
            color="primary"
            size={GLYPH_SIZE.section}
            onPress={() => {
              aboutTab.set("updates");
              settingsSection.set("about");
              go("settings");
            }}
          />
        ) : null}
        <IconButton icon="Settings" label={t("nav.settings")} hint={t("nav.settings")} size={GLYPH_SIZE.nav} color={screen() === "settings" ? "primary" : "muted-foreground"} onPress={() => go("settings")} />
      </View>
    </View>
  );
}

/**
 * Left sidebar with the workspaces: Projects (with expandable project/task Tree and `+ New project`),
 * Studio, and Settings pinned at the footer.
 */
function ExpandedSidebar() {
  cleanup(() => {
    searchInput = undefined;
    resetProjectDrag();
  });
  effect(() => {
    if (!dragActive()) return;
    return keymap.bind("escape", cancelProjectDrag, { when: "always" });
  });
  const creatingProject = (): boolean => screen() === "projects" && form()?.kind === "project" && form()?.mode === "create";
  const inProjectsWorkspace = (): boolean => screen() === "projects" || screen() === "tasks" || screen() === "task";
  const projects = () => {
    const q = query();
    return snapshot().projects.filter(
      (p) => q === "" || p.name.toLowerCase().includes(q) || ownTasks(p.id, false).length > 0,
    );
  };
  const treeItems = (): TreeItem[] => {
    const q = query();
    return projects().map((p) => {
      const matches = q === "" || p.name.toLowerCase().includes(q);
      const tasks = ownTasks(p.id, matches);
      return {
        id: projectNodeId(p.id),
        label: p.name,
        children: tasks.map((task) => ({
          id: taskNodeId(task.id),
          label: taskName(task),
        })),
      };
    });
  };
  const expandedIds = (): string[] =>
    projects()
      .filter((p) => projectExpanded(p.id))
      .map((p) => projectNodeId(p.id));
  const expandableProjects = () => projects().filter((p) => ownTasks(p.id, true).length > 0);
  const allProjectsOpen = (): boolean => {
    const rows = expandableProjects();
    return rows.length > 0 && rows.every((p) => projectExpanded(p.id));
  };
  const toggleAllProjects = (): void => {
    const next = !allProjectsOpen();
    const updates: Record<string, boolean> = {};
    for (const p of projects()) updates[p.id] = next;
    folded.set({ ...folded(), ...updates });
  };
  const selectedNode = (): string | null => {
    if (screen() === "task" && selectedTaskId() !== null) return taskNodeId(selectedTaskId()!);
    if (screen() === "projects" && selectedProjectId() !== null) return projectNodeId(selectedProjectId()!);
    return null;
  };
  const handleExpandedChange = (nextExpanded: string[]): void => {
    if (query() !== "") return;
    const prevSet = new Set(expandedIds());
    const nextSet = new Set(nextExpanded);
    const updates: Record<string, boolean> = {};
    for (const p of projects()) {
      const nid = projectNodeId(p.id);
      const was = prevSet.has(nid);
      const now = nextSet.has(nid);
      if (was !== now) updates[p.id] = now;
    }
    if (Object.keys(updates).length > 0) {
      folded.set({ ...folded(), ...updates });
    }
  };
  const activateNode = (nodeId: string): void => {
    if (nodeId.startsWith(PROJECT_PREFIX)) {
      openProject(nodeId.slice(PROJECT_PREFIX.length));
    } else if (nodeId.startsWith(TASK_PREFIX)) {
      openTaskView(nodeId.slice(TASK_PREFIX.length));
    }
  };
  return (
    <View
      accessibilityLabel="sidebar"
      class="h-full w-full min-h-0 min-w-0 shrink-0 flex-col overflow-hidden rounded-(--radius) border border-border/80 bg-card"
    >
      <View class="shrink-0">
        <View class="flex-row items-center gap-1 px-2 pt-2">
          <View class="min-w-0 flex-1">
            <NavRow icon="Plus" label={t("nav.newProject")} active={creatingProject()} onPress={() => { go("projects"); openProjectCreate(); }} />
          </View>
          <IconButton icon="PanelLeftClose" label="sidebar-close" hint={t("title.closeLeft")} size={GLYPH_SIZE.nav} onPress={toggleLeft} />
        </View>
        <View class="gap-0.5 px-2 pt-0.5">
          <NavRow icon="FolderKanban" label={t("nav.projects")} active={inProjectsWorkspace() && !creatingProject()} onPress={() => go("projects")} />
          <NavRow icon="Sparkles" label={t("ux.v2.nav.studio")} active={screen() === "studio" || screen() === "explore"} onPress={() => openStudio()} />
        </View>
        <View class="mt-2.5 border-t border-border/80 pt-2.5">
          <View class="flex-row items-center gap-2 px-4 pb-1.5" accessibilityLabel="sidebar-projects-heading">
            <Glyph name="FolderKanban" size={GLYPH_SIZE.section} tone="neutral" />
            <Text class="min-w-0 flex-1 truncate text-xs font-medium tracking-wide uppercase text-muted-foreground">{t("nav.projects")}</Text>
            <IconButton
              icon={allProjectsOpen() ? "ChevronsDownUp" : "ChevronsUpDown"}
              label="sidebar-fold-all"
              hint={allProjectsOpen() ? t("sidebar.collapseAll") : t("sidebar.expandAll")}
              disabled={query() !== "" || expandableProjects().length === 0}
              color="muted-foreground"
              size={GLYPH_SIZE.action}
              boxClass="size-6 shrink-0"
              onPress={toggleAllProjects}
            />
          </View>
          <View class="flex-row items-center gap-1.5 px-2 pb-2">
            <SearchField
              label={t("nav.search")}
              inputRef={(node) => { searchInput = node; }}
              value={search()}
              onChange={(value) => search.set(value)}
              placeholder={t("common.search")}
            />
            <IconButton
              icon="Archive"
              label="sidebar-archived"
              hint={showArchived() ? t("nav.hideArchived") : t("nav.showArchived")}
              color={showArchived() ? "primary" : "muted-foreground"}
              size={GLYPH_SIZE.action}
              onPress={() => showArchived.set(!showArchived())}
            />
          </View>
        </View>
      </View>
      <View class="min-h-0 flex-1 px-2 pt-1.5 pb-3.5" accessibilityLabel="sidebar-projects">
        {projects().length === 0 ? (
          query() !== "" ? (
            <Text class="px-2 py-1 text-xs text-muted-foreground">{t("nav.noResults")}</Text>
          ) : screen() !== "projects" ? (
            <EmptyState
              icon="FolderPlus"
              text={t("nav.noProjects")}
              label="sidebar-no-projects"
              action={{ label: t("nav.newProject"), icon: "Plus", accessibilityLabel: "sidebar-empty-new-project", onPress: () => { go("projects"); openProjectCreate(); } }}
            />
          ) : null
        ) : (
          <Tree
            accessibilityLabel={t("nav.projects")}
            items={treeItems()}
            expanded={expandedIds()}
            selected={selectedNode()}
            reveal
            class="min-h-0 flex-1"
            listClass="gap-0.5 pb-2"
            itemClass={`min-w-0 ${animated() ? "transition-colors" : ""} ${round("control")} ${FOCUS}`}
            onExpandedChange={(event) => handleExpandedChange(event.expanded)}
            onSelectedChange={(event) => activateNode(event.selected)}
            onAction={(event) => activateNode(event.id)}
            renderItem={(entry: TreeEntry) =>
              entry.id.startsWith(PROJECT_PREFIX) ? (
                <ProjectTreeRow id={entry.id.slice(PROJECT_PREFIX.length)} />
              ) : (
                <TaskTreeRow id={entry.id.slice(TASK_PREFIX.length)} />
              )
            }
          />
        )}
      </View>
      <View class="shrink-0 flex-row items-center gap-1 border-t border-border/80 px-2 py-2" accessibilityLabel="sidebar-footer">
        <View class="min-w-0 flex-1">
          <NavRow icon="Settings" label={t("nav.settings")} active={screen() === "settings"} onPress={() => go("settings")} />
        </View>
        {updateAvailable() ? (
          <IconButton
            icon="Download"
            label="update-available"
            hint={t("settings.updates")}
            color="primary"
            size={GLYPH_SIZE.section}
            onPress={() => {
              aboutTab.set("updates");
              settingsSection.set("about");
              go("settings");
            }}
          />
        ) : null}
      </View>
    </View>
  );
}

export function Sidebar() {
  return <>{collapsed() ? <Strip /> : <ExpandedSidebar />}</>;
}
