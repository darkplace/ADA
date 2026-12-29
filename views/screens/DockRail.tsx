import { Scroll, Text, View, cleanup, effect, signal, type GestureResponderEvent, type JSX } from "nsh";
import {
  Button,
  ContextMenu,
  MenuItem,
  MenuSeparator,
  Popover,
  Toolbar,
  ToolbarSeparator,
} from "nsh/base";
import { GLYPH_SIZE, Glyph, type GlyphTone } from "../glyph";
import { allPanels, isPanelPinned, railPanels, type PanelGroup, type RailPanelEntry } from "../panel-defs";
import { closePanel, openPanel, panelState, pinPanel, setPanelOrder, togglePanel, togglePin } from "../panels";
import { openBuilderWorkspace } from "../builder-workspace";
import { movePanelTo, panelDragTarget, panelRailCenters, type RailRowBox } from "../panel-rail-drag";
import { registerPanelOpener, animated, t } from "../store";
import { DISABLED, FOCUS, HintBox, Tip, round } from "../ui/kit";

registerPanelOpener(openPanel);

const ACTIVE_TONE_CLASS: Record<GlyphTone, string> = {
  primary: "border border-primary/40 bg-primary/15 hover:bg-primary/20",
  success: "border border-success/40 bg-success/15 hover:bg-success/20",
  warning: "border border-warning/40 bg-warning/15 hover:bg-warning/20",
  violet: "border border-chart-3/40 bg-chart-3/15 hover:bg-chart-3/20",
  rose: "border border-destructive/40 bg-destructive/15 hover:bg-destructive/20",
  destructive: "border border-destructive/40 bg-destructive/15 hover:bg-destructive/20",
  neutral: "border border-border bg-muted hover:bg-accent",
};

const menuItemClass = (): string => `flex flex-row items-center gap-2 px-2 py-1.5 text-xs text-foreground hover:bg-accent focus:bg-accent ${animated() ? "transition-colors" : ""} ${round("control")}`;

const GROUP_ORDER: readonly PanelGroup[] = ["task", "tools", "system", "plugins"];

// ---- Rail drag state (module level, by id) ---------------------------------------------------
//
// Kept outside the rows so a rail recomposed by pin/unpin/order never inherits a transform or a
// stale drag from a row that was reused. Every row and separator reports its frame with `onLayout`;
// the destination comes from the real row centres.

const DRAG_THRESHOLD = 6;
const CLICK_GUARD_MS = 250;

const railBoxes = new Map<string, RailRowBox>();
const dragId = signal<string | null>(null);
const dragDy = signal(0);
const dragFrom = signal<number | null>(null);
const dragTo = signal<number | null>(null);
let dragOriginY: number | null = null;
let dragPendingDy = 0;
let dragLastY = 0;
let lastRailDragAt = 0;
let railListKey = "";

function groupLabel(group: PanelGroup): string {
  switch (group) {
    case "task":
      return t("tui.layer.task");
    case "tools":
      return t("builder.settings.tools");
    case "system":
      return t("settings.group.system");
    case "plugins":
      return t("plugins.title");
  }
}

function RailTooltip(props: { text: string }) {
  return <HintBox text={props.text} placement="left" offset={6} />;
}

/** The pointer Y of a responder event: `GestureResponderEvent` extends `TouchPoint`, with a fallback to `nativeEvent`. */
function pageYOf(event: GestureResponderEvent): number | null {
  const native = event.nativeEvent;
  const value =
    typeof event.pageY === "number" && Number.isFinite(event.pageY)
      ? event.pageY
      : native !== undefined && native !== null && typeof native.pageY === "number" && Number.isFinite(native.pageY)
        ? native.pageY
        : null;
  return value;
}

const currentRailEntries = (): RailPanelEntry[] =>
  railPanels(panelState().pinned, panelState().active, panelState().order);

const railIds = (entries: readonly RailPanelEntry[]): string[] => entries.map((entry) => entry.id);

const railSeparatorKeys = (entries: readonly RailPanelEntry[]): (string | null)[] =>
  entries.map((entry, index) =>
    index > 0 && entries[index - 1]!.group !== entry.group ? `sep:${entry.id}` : null,
  );

const railCenters = (entries: readonly RailPanelEntry[]): number[] =>
  panelRailCenters(railIds(entries), railBoxes, railSeparatorKeys(entries));

function resetRailDrag(): void {
  dragId.set(null);
  dragDy.set(0);
  dragFrom.set(null);
  dragTo.set(null);
  dragOriginY = null;
  dragPendingDy = 0;
  dragLastY = 0;
}

function cancelRailDrag(): void {
  if (dragId() !== null) lastRailDragAt = Date.now();
  resetRailDrag();
}

function grantRailDrag(id: string, pageY: number | null): void {
  if (dragId() !== null) return;
  const entries = currentRailEntries();
  const ids = railIds(entries);
  const from = ids.indexOf(id);
  if (from < 0) return;
  const y = pageY ?? (dragOriginY !== null ? dragOriginY + dragPendingDy : 0);
  const origin = dragOriginY ?? y - dragPendingDy;
  dragOriginY = origin;
  dragLastY = y;
  const dy = y - origin;
  dragId.set(id);
  dragFrom.set(from);
  dragTo.set(panelDragTarget(railCenters(entries), from, dy));
  dragDy.set(dy);
}

function moveRailDrag(id: string, pageY: number | null): void {
  if (dragId() !== id) return;
  const y = pageY ?? dragLastY;
  const origin = dragOriginY ?? y;
  dragLastY = y;
  const dy = y - origin;
  const from = dragFrom();
  const entries = currentRailEntries();
  dragDy.set(dy);
  if (from !== null) dragTo.set(panelDragTarget(railCenters(entries), from, dy));
}

function releaseRailDrag(id: string, pageY: number | null, onMoveTo: (id: string, to: number) => void): void {
  if (dragId() !== id) {
    resetRailDrag();
    return;
  }
  const y = pageY ?? dragLastY;
  const origin = dragOriginY ?? y;
  const dy = y - origin;
  const from = dragFrom();
  const entries = currentRailEntries();
  const to = from === null ? null : panelDragTarget(railCenters(entries), from, dy);
  if (Math.abs(dy) >= DRAG_THRESHOLD) lastRailDragAt = Date.now();
  resetRailDrag();
  if (from !== null && to !== null && to !== from) onMoveTo(id, to);
}

function RailItem(props: {
  entry: RailPanelEntry;
  index: number;
  total: number;
  onMove: (id: string, delta: number) => void;
  onMoveTo: (id: string, to: number) => void;
}) {
  const entry = () => props.entry;
  const active = () => panelState().active === entry().id;
  const pinned = () => isPanelPinned(panelState().pinned, entry().id);
  const dragging = () => dragId() === entry().id;

  const itemClass = () => {
    const base = `size-10 items-center justify-center ${FOCUS} ${DISABLED} ${round("control")}`;
    if (dragging()) {
      return `${base} border border-primary bg-card shadow-lg`;
    }
    return `${base} ${
      active()
        ? ACTIVE_TONE_CLASS[entry().tone]
        : "border border-transparent hover:bg-accent active:bg-accent/80"
    } ${animated() ? "transition-colors" : ""}`;
  };

  const toggleItem = () => {
    if (dragId() !== null || Date.now() - lastRailDragAt < CLICK_GUARD_MS) return;
    if (active()) closePanel();
    else openPanel(entry().id);
  };
  const moveFromMenu = (delta: number) => {
    props.onMove(entry().id, delta);
  };

  const indicator = (): "top" | "bottom" | null => {
    const from = dragFrom();
    const to = dragTo();
    if (dragId() === null || from === null || to === null || to === from) return null;
    if (to < from && props.index === to) return "top";
    if (to > from && props.index === to) return "bottom";
    return null;
  };

  const dropLine = (where: "top" | "bottom") => (
    <View
      testID="panel-rail-drop-indicator"
      class="absolute left-1 right-1 h-0.5 rounded-full bg-primary"
      style={{ ...(where === "top" ? { top: -3 } : { bottom: -3 }), zIndex: 30, pointerEvents: "none" }}
    />
  );

  return (
    <View
      tooltip={<RailTooltip text={entry().title} />}
      class="relative size-10 shrink-0"
      style={{
        zIndex: dragging() ? 30 : undefined,
        cursor: "default",
      }}
      onLayout={(event) => {
        const height = event.bounds.size.height;
        if (Number.isFinite(height) && height > 0) {
          railBoxes.set(entry().id, { top: event.bounds.origin.y, height });
        }
      }}
      onStartShouldSetResponderCapture={(event) => {
        if (dragId() === null) {
          dragOriginY = pageYOf(event);
          dragPendingDy = 0;
        }
        return false;
      }}
      onMoveShouldSetResponder={(event, state) => {
        if (dragId() !== null) return false;
        const y = pageYOf(event);
        const dy =
          state !== undefined && state !== null && typeof state.dy === "number" && Number.isFinite(state.dy)
            ? state.dy
            : dragOriginY !== null && y !== null
              ? y - dragOriginY
              : 0;
        dragPendingDy = dy;
        return Math.abs(dy) > DRAG_THRESHOLD;
      }}
      onResponderTerminationRequest={() => false}
      onResponderGrant={(event) => grantRailDrag(entry().id, pageYOf(event))}
      onResponderMove={(event) => moveRailDrag(entry().id, pageYOf(event))}
      onResponderRelease={(event) => releaseRailDrag(entry().id, pageYOf(event), props.onMoveTo)}
      onResponderTerminate={cancelRailDrag}
    >
      {indicator() === "top" ? dropLine("top") : null}
      {indicator() === "bottom" ? dropLine("bottom") : null}
      {dragging() ? (
        <View
          testID={`panel-rail-placeholder-${entry().id}`}
          class={`absolute inset-0 border border-dashed border-primary/40 bg-primary/10 ${round("control")}`}
          style={{ opacity: 0.6, pointerEvents: "none" }}
        />
      ) : null}
      <ContextMenu
        popupClass={`z-50 min-w-44 border border-border bg-popover p-1 text-popover-foreground shadow-md ${round("card")}`}
        trigger={
          <Button
            accessibilityLabel={`panel-rail-${entry().id}`}
            selected={active()}
            onPress={toggleItem}
            class={itemClass()}
            style={{
              cursor: dragging() ? "grabbing" : "default",
              ...(dragging()
                ? { transform: `translateY(${dragDy()}px) scale(1.04)`, zIndex: 30 }
                : {}),
            }}
          >
            <Glyph
              name={entry().icon}
              size={GLYPH_SIZE.rail}
              tone={active() ? entry().tone : "neutral"}
            />
          </Button>
        }
      >
        <MenuItem onSelect={toggleItem} class={menuItemClass()}>
          <Glyph
            name={active() ? "PanelRightClose" : "PanelRightOpen"}
            size={GLYPH_SIZE.badge}
            tone="neutral"
          />
          <Text class="text-xs text-foreground">
            {active() ? t("common.close") : t("common.open")}
          </Text>
        </MenuItem>
        {entry().id === "builder" ? (
          <MenuItem accessibilityLabel="panel-rail-builder-workspace" onSelect={() => { openBuilderWorkspace(); }} class={menuItemClass()}>
            <Glyph name="Maximize2" size={GLYPH_SIZE.badge} tone="primary" />
            <Text class="text-xs text-foreground">{t("common.open")}</Text>
          </MenuItem>
        ) : null}
        <MenuSeparator class="my-1 h-px bg-border" />
        <MenuItem
          accessibilityLabel={`panel-rail-move-up-${entry().id}`}
          disabled={props.index === 0}
          onSelect={() => moveFromMenu(-1)}
          class={`${menuItemClass()} disabled:opacity-50`}
        >
          <Glyph name="ChevronUp" size={GLYPH_SIZE.badge} tone="neutral" />
          <Text class="text-xs text-foreground">{t("chain.moveUp")}</Text>
        </MenuItem>
        <MenuItem
          accessibilityLabel={`panel-rail-move-down-${entry().id}`}
          disabled={props.index === props.total - 1}
          onSelect={() => moveFromMenu(1)}
          class={`${menuItemClass()} disabled:opacity-50`}
        >
          <Glyph name="ChevronDown" size={GLYPH_SIZE.badge} tone="neutral" />
          <Text class="text-xs text-foreground">{t("chain.moveDown")}</Text>
        </MenuItem>
        <MenuSeparator class="my-1 h-px bg-border" />
        <MenuItem
          accessibilityLabel={`panel-rail-pin-${entry().id}`}
          onSelect={() => pinPanel(entry().id, !pinned())}
          class={menuItemClass()}
        >
          <Glyph
            name={pinned() ? "PinOff" : "Pin"}
            size={GLYPH_SIZE.badge}
            tone={pinned() ? "primary" : "neutral"}
          />
          <Text class="text-xs text-foreground">
            {pinned() ? t("task.unpin") : t("task.pin")}
          </Text>
        </MenuItem>
      </ContextMenu>
    </View>
  );
}

function MoreMenuRow(props: { entry: RailPanelEntry; onOpen: () => void }) {
  const entry = () => props.entry;
  const active = () => panelState().active === entry().id;
  const pinned = () => isPanelPinned(panelState().pinned, entry().id);
  return (
    <View class="flex-row items-center gap-1">
      <Tip tip={<RailTooltip text={entry().title} />} class="min-w-0 flex-1">
        <Button
          accessibilityLabel={`panel-more-open-${entry().id}`}
          selected={active()}
          onPress={() => {
            props.onOpen();
            openPanel(entry().id);
          }}
          class={`h-8 w-full min-w-0 flex-row items-center justify-start gap-2 px-2 ${
            active() ? "bg-accent" : "hover:bg-accent active:bg-accent/80"
          } ${animated() ? "transition-colors" : ""} ${FOCUS} ${DISABLED} ${round("control")}`}
        >
          <Glyph name={entry().icon} size={GLYPH_SIZE.card} tone={entry().tone} />
          <Text class="min-w-0 flex-1 truncate text-sm text-foreground">{entry().title}</Text>
        </Button>
      </Tip>
      <View
        tooltip={<RailTooltip text={pinned() ? t("task.unpin") : t("task.pin")} />}
        class="shrink-0"
      >
        <Button
          accessibilityLabel={`panel-more-pin-${entry().id}`}
          selected={pinned()}
          onPress={() => togglePin(entry().id)}
          class={`size-7 items-center justify-center ${
            pinned() ? "bg-accent hover:bg-accent/80" : "hover:bg-accent active:bg-accent/80"
          } ${animated() ? "transition-colors" : ""} ${FOCUS} ${DISABLED} ${round("control")}`}
        >
          <Glyph
            name={pinned() ? "PinOff" : "Pin"}
            size={GLYPH_SIZE.action}
            tone={pinned() ? "primary" : "neutral"}
          />
        </Button>
      </View>
    </View>
  );
}

function MoreMenu() {
  const open = signal(false);
  const grouped = () => {
    const panels = allPanels();
    const rank = new Map((panelState().order ?? []).map((id, index) => [id, index]));
    const ordered = (items: RailPanelEntry[]) =>
      items.slice().sort((a, b) => {
        const ra = rank.get(a.id);
        const rb = rank.get(b.id);
        if (ra !== undefined && rb !== undefined) return ra - rb;
        if (ra !== undefined) return -1;
        if (rb !== undefined) return 1;
        return 0;
      });
    return GROUP_ORDER.map((group) => ({
      group,
      items: ordered(panels.filter((entry) => entry.group === group)),
    })).filter((section) => section.items.length > 0);
  };
  return (
    <View tooltip={<RailTooltip text={t("pixelvibing.more")} />} class="shrink-0">
      <Popover
        open={open()}
        onOpenChange={(event) => open.set(event.open)}
        onCancel={() => open.set(false)}
        placement="left"
        align="end"
        offset={8}
        closeOnEscape
        closeOnPressOutside
        popupClass={`w-64 border border-border bg-popover p-1.5 text-popover-foreground shadow-xl ${round("surface")}`}
        trigger={
          <Button
            accessibilityLabel="panel-more"
            expanded={open()}
            hasPopup
            class={`size-10 items-center justify-center ${
              open() ? "bg-accent" : "hover:bg-accent active:bg-accent/80"
            } ${animated() ? "transition-colors" : ""} ${FOCUS} ${DISABLED} ${round("control")}`}
          >
            <Glyph name="Ellipsis" size={GLYPH_SIZE.rail} color={open() ? "foreground" : "muted-foreground"} />
          </Button>
        }
      >
        <Scroll class="max-h-96 min-h-0 w-full" contentClass="flex-col gap-0.5">
          {grouped().map((section, index) => (
            <View class="flex-col gap-0.5">
              {index > 0 ? <View class="my-1 h-px bg-border/70" /> : null}
              <Text class="px-2 pt-1 pb-0.5 text-xs font-semibold uppercase tracking-wide text-muted-foreground">
                {groupLabel(section.group)}
              </Text>
              {section.items.map((entry) => (
                <MoreMenuRow entry={entry} onOpen={() => open.set(false)} />
              ))}
            </View>
          ))}
        </Scroll>
      </Popover>
    </View>
  );
}

/**
 * The right-hand dock rail rendered natively inside NSH: dock open/close toggle at the top,
 * scrollable pinned and active icons grouped by type with separators, draggable to reorder
 * (persisted in `panel.state.order`), and the grouped `More` popover at the bottom.
 */
export function DockRail() {
  cleanup(() => {
    resetRailDrag();
    railBoxes.clear();
    railListKey = "";
  });
  effect(() => {
    const entries = railPanels(panelState().pinned, panelState().active, panelState().order);
    const key = entries
      .map((entry, index) => `${entry.group}:${entry.id}${index > 0 && entries[index - 1]!.group !== entry.group ? "+sep" : ""}`)
      .join("|");
    if (key === railListKey) return;
    railListKey = key;
    resetRailDrag();
    const keep = new Set<string>();
    entries.forEach((entry, index) => {
      keep.add(entry.id);
      if (index > 0 && entries[index - 1]!.group !== entry.group) keep.add(`sep:${entry.id}`);
    });
    for (const id of [...railBoxes.keys()]) {
      if (!keep.has(id)) railBoxes.delete(id);
    }
  });
  const dockOpen = () => panelState().active !== null;
  const visiblePanels = () => currentRailEntries();
  const moveTo = (id: string, to: number) => {
    const ids = visiblePanels().map((entry) => entry.id);
    const from = ids.indexOf(id);
    if (from < 0) return;
    const next = movePanelTo(ids, from, to);
    if (next !== null) setPanelOrder(next);
  };
  const moveById = (id: string, delta: number) => {
    const ids = visiblePanels().map((entry) => entry.id);
    const from = ids.indexOf(id);
    if (from < 0) return;
    moveTo(id, Math.max(0, Math.min(ids.length - 1, from + delta)));
  };
  const railChildren = (): JSX.Element[] => {
    const entries = visiblePanels();
    const out: JSX.Element[] = [];
    entries.forEach((entry, index) => {
      if (index > 0 && entries[index - 1]!.group !== entry.group) {
        out.push(
          <ToolbarSeparator
            testID={`panel-rail-separator-${entry.id}`}
            class="my-0.5 h-px w-7 shrink-0 bg-border/70"
            onLayout={(event) => {
              const height = event.bounds.size.height;
              if (Number.isFinite(height) && height > 0) {
                railBoxes.set(`sep:${entry.id}`, { top: event.bounds.origin.y, height });
              }
            }}
          />,
        );
      }
      out.push(
        <RailItem
          entry={entry}
          index={index}
          total={entries.length}
          onMove={moveById}
          onMoveTo={moveTo}
        />,
      );
    });
    return out;
  };
  return (
    <Toolbar
      axis="vertical"
      accessibilityLabel="panel-rail"
      class={`h-full w-12 shrink-0 flex-col items-center gap-1 border border-border/70 bg-card/80 py-2 ${round("surface")}`}
    >
      <View tooltip={<RailTooltip text={dockOpen() ? t("common.close") : t("common.open")} />} class="shrink-0">
        <Button
          accessibilityLabel="panel-rail-toggle"
          onPress={togglePanel}
          class={`size-10 items-center justify-center hover:bg-accent active:bg-accent/80 ${animated() ? "transition-colors" : ""} ${FOCUS} ${DISABLED} ${round("control")}`}
        >
          <Glyph
            name={dockOpen() ? "PanelRightClose" : "PanelRightOpen"}
            size={GLYPH_SIZE.rail}
            color="muted-foreground"
          />
        </Button>
      </View>
      <ToolbarSeparator class="my-0.5 h-px w-7 shrink-0 bg-border/70" />
      <Scroll class="min-h-0 w-full flex-1" contentClass="flex-col items-center gap-1">
        {railChildren()}
      </Scroll>
      <ToolbarSeparator class="my-0.5 h-px w-7 shrink-0 bg-border/70" />
      <MoreMenu />
    </Toolbar>
  );
}
