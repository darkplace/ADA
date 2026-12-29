import { Scroll, Text, View } from "nsh";
import { ContextMenu, MenuItem, Tab, Tabs } from "nsh/base";
import { GLYPH_SIZE, Glyph } from "../glyph";
import { closeTaskTab, openTaskView, screen, selectedTaskId, snapshot, t, taskTabs } from "../store";
import { DISABLED, FOCUS, HintBox, IconButton, round, Tip } from "../ui/kit";

const MENU_ITEM = `flex flex-row items-center gap-2 px-2 py-1.5 text-xs text-foreground hover:bg-accent focus:bg-accent ${round("control")}`;

/**
 * The open tasks as tabs above the screen (the legacy `TaskTabs`): the sidebar is the index, the
 * strip is the workbench. Pressing a tab opens it; its cross closes it. Ctrl+Tab walks the same
 * strip (`cycleTaskTab`). With no open task the strip renders nothing.
 */

function tabLabel(id: string): string {
  const task = snapshot().tasks.find((row) => row.id === id);
  if (task === undefined) return id;
  return task.title || task.request.split("\n")[0].slice(0, 80) || id;
}

function TaskTab(props: { id: string }) {
  const label = (): string => tabLabel(props.id);
  const active = (): boolean => screen() === "task" && selectedTaskId() === props.id;
  return (
    <ContextMenu
      popupClass={`z-50 min-w-44 border border-border bg-popover p-1 text-popover-foreground shadow-md ${round("card")}`}
      trigger={
        <View
          class={`h-7 max-w-56 shrink-0 flex-row items-center gap-0.5 overflow-hidden border ${active() ? "border-border bg-accent text-foreground shadow-sm" : "border-transparent text-muted-foreground hover:bg-accent/60"} ${round("control")}`}
        >
          <Tip tip={<HintBox text={label()} wide />} class="min-w-0 flex-1 overflow-hidden">
            <Tab
              accessibilityLabel={`task-tab ${label()}`}
              selected={active()}
              onPress={() => openTaskView(props.id)}
              class={`h-full min-w-0 flex-1 flex-row items-center overflow-hidden ps-2.5 pe-1 hover:bg-accent/50 hover:text-foreground ${FOCUS} ${DISABLED}`}
            >
              <Text class={`min-w-0 max-w-44 flex-1 truncate text-xs ${active() ? "font-medium text-foreground" : "text-muted-foreground"}`}>
                {label()}
              </Text>
            </Tab>
          </Tip>
          <IconButton
            icon="X"
            label={`${t("common.close")} ${label()}`}
            hint={t("common.close")}
            size={GLYPH_SIZE.badge}
            onPress={() => closeTaskTab(props.id)}
          />
        </View>
      }
    >
      <MenuItem onSelect={() => closeTaskTab(props.id)} class={MENU_ITEM}>
        <Glyph name="X" size={GLYPH_SIZE.badge} tone="neutral" />
        <Text class="text-xs text-foreground">{t("panel.closeTab")}</Text>
      </MenuItem>
    </ContextMenu>
  );
}

export function TaskTabs() {
  return (
    <>
      {taskTabs().length === 0 ? null : (
        <View
          accessibilityLabel="task-tabs"
          class="shrink-0 overflow-hidden rounded-(--radius) border border-border/80 bg-card/90 px-1.5 py-1"
        >
          <Scroll horizontal scrollbar={false} class="min-h-7 w-full" contentClass="flex-row items-center" accessibilityLabel={t("task.tabs")}>
            <Tabs
              orientation="horizontal"
              accessibilityLabel={t("task.tabs")}
              class="flex-row items-center gap-1"
              indicatorClass={`inset-y-0 border border-border bg-accent shadow-sm ${round("control")}`}
            >
              {taskTabs().map((id) => (
                <TaskTab id={id} />
              ))}
            </Tabs>
          </Scroll>
        </View>
      )}
    </>
  );
}
