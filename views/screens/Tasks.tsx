import { Scroll, View } from "nsh";
import { Chip } from "../ui/inputs";
import { ActionButton, fullTip, round, Tip } from "../ui/kit";
import { Count, EmptyState, SectionCard } from "../ui/surfaces";
import {
  form,
  go,
  openProjectCreate,
  openTaskCreate,
  projectTasks,
  selectProject,
  selectedProjectId,
  snapshot,
  t,
} from "../store";
import { TaskForm } from "./TaskForm";
import { TaskTable } from "./TaskRows";

const LIVE = ["running"];

/**
 * The project strip's chips are `h-8` (32 points) with a `gap-1` (4) between rows, so three rows
 * take exactly 104: a taller box (`7.5rem`, 120) drew a fourth row cut in half through its middle.
 */
const CHIP_ROW = 32;
const CHIP_GAP = 4;
const STRIP_ROWS = 3;
const STRIP_MAX = STRIP_ROWS * CHIP_ROW + (STRIP_ROWS - 1) * CHIP_GAP;

/** The card of the project's tasks: the legacy header with its count, the table, and New task. */
function TasksCard() {
  const live = () => projectTasks().filter((task) => LIVE.includes(task.state)).length;
  return (
    <SectionCard header="tinted"
      label="tasks-table"
      title={t("project.tasks")}
      icon="ListTodo"
      tone="primary"
      class="min-h-0 flex-1"
      action={
        <View class="flex-row flex-wrap items-center gap-2">
          <Count icon="ListTodo" text={`${projectTasks().length} ${t("usage.tasks")}`} label="tasks-count" />
          {live() > 0 ? <Count icon="Loader2" tone="primary" text={`${live()} ${t("state.running")}`} label="tasks-live" /> : null}
          <ActionButton
            icon="Plus"
            label={t("project.newTask")}
            primary
            disabled={selectedProjectId() === null}
            onPress={() => openTaskCreate(selectedProjectId()!)}
          />
        </View>
      }
    >
      <TaskTable />
    </SectionCard>
  );
}

/** With no project there is no table to fill: the way out is a project. */
function NoProject() {
  return (
    <View class="p-4" accessibilityLabel="tasks-no-project">
      <EmptyState
        icon="FolderPlus"
        text={t("builder.noProject")}
        action={{
          label: t("nav.newProject"),
          icon: "Plus",
          accessibilityLabel: "tasks-no-project-new",
          onPress: () => {
            go("projects");
            openProjectCreate();
          },
        }}
      />
    </View>
  );
}

export function Tasks() {
  return (
    <View class="min-h-0 min-w-0 flex-1 gap-3" accessibilityLabel="tasks-screen">
      {/*
        The projects are a strip of at most three rows: with many projects it scrolls instead of
        taking the table's height (twenty-six projects at a narrow centre left the table without a
        row on screen at 960x600). The sidebar still lists every project, so nothing is lost.
      */}
      <Scroll
        class="min-w-0 shrink-0"
        style={{ maxHeight: STRIP_MAX }}
        contentClass="flex-row flex-wrap items-center gap-1"
        accessibilityLabel="tasks-projects"
      >
        {snapshot().projects.map((p) => (
          <Tip tip={fullTip(p.name)} class="min-w-0 max-w-full">
            <Chip truncate label={p.name} active={selectedProjectId() === p.id} onPress={() => selectProject(p.id)} />
          </Tip>
        ))}
      </Scroll>

      {/*
        The table takes the whole centre; a task's detail lives in TaskView and the dock, not beside it.
        It keeps every column: the four columns while they fit and the stacked row below that. The
        New and Edit form (Alt+N, Alt+E) takes the table's place while it is open.
      */}
      <View class="min-h-0 flex-1" accessibilityLabel="tasks-body">
        {snapshot().projects.length === 0 ? (
          <NoProject />
        ) : form()?.kind === "task" ? (
          <View class={`min-h-0 flex-1 border border-border bg-card ${round("card")}`} accessibilityLabel="tasks-form">
            <Scroll class="flex-1" contentClass="gap-1 p-4">
              <TaskForm />
            </Scroll>
          </View>
        ) : (
          <TasksCard />
        )}
      </View>
    </View>
  );
}
