// The panel vocabulary lives in `ui/` (change `ui-native-kit`); what is left here is what only a
// panel uses: the way out of an empty dock and the blocks of the panel pages.
import { computed, View } from "nsh";
import type { TaskEventRow } from "../../types";
import type { IconName } from "../../icons";
import { go, openProjectCreate, snapshot, t } from "../../store";
import { EmptyState } from "../../ui/surfaces";

export { ActionButton, ActionToolbar, ActionToolbarGroup, ActionToolbarSeparator, IconButton, Section, clip, fill, fmt } from "../../ui/kit";
export { ChipGroup } from "../../ui/inputs";
export { Badge, card, cardSolid, CollapsibleSection, Count, EmptyState, ErrorBanner, GoalBadge, Metric, StateBadge, type BadgeTone, type BadgeToneName } from "../../ui/surfaces";
export { Ring, type RingTone } from "../../ui/data";

export const PANEL_SCROLLBAR = {
  mode: "always",
  vertical: {
    class: "absolute inset-y-1.5 end-0 w-2.5 p-0.5",
    thumbClass: "w-full rounded-full bg-foreground/30 hover:bg-foreground/50",
  },
} as const;

/**
 * What a panel shows when the dock is open on a screen with no task (or project) to speak of: the
 * panel's own glyph, one honest line and the way to get one. With no project at all the way is a
 * new project; otherwise it is the task list. It draws no control of the panel itself.
 */
export function NoContext(props: { icon: IconName; text: string; label?: string }) {
  const noProjects = computed(() => snapshot().projects.length === 0);
  return (
    <EmptyState
      icon={props.icon}
      text={props.text}
      label={props.label}
      action={
        noProjects()
          ? {
              label: t("nav.newProject"),
              icon: "Plus",
              accessibilityLabel: "panel-new-project",
              onPress: () => {
                go("projects");
                openProjectCreate();
              },
            }
          : { label: t("panel.openTask"), icon: "ListTodo", accessibilityLabel: "panel-go-tasks", onPress: () => go("tasks") }
      }
    />
  );
}

/** The payload the shell attached to an event, when it attached one. */
export function payloadOf(row: TaskEventRow): Record<string, unknown> | null {
  const payload = row.payload;
  return payload !== null && typeof payload === "object" && !Array.isArray(payload) ? (payload as Record<string, unknown>) : null;
}
