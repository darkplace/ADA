import { effect, host, signal, untracked, windowSize } from "nsh";
import { compact, snapshot } from "./store";

/**
 * The width range the shell accepts for the dock (`ada-app/src/panel.rs`: `MIN_WIDTH = 320`,
 * `MAX_WIDTH = 760`). The views must accept everything the shell stores: a range narrower than the
 * shell's cuts a stored width the person chose (`380` is drawn at `300`), and a drag can ask for a
 * width the shell refuses.
 */
export const PANEL_MIN_WIDTH = 320;
export const PANEL_MAX_WIDTH = 760;
export const PANEL_DEFAULT_WIDTH = 380;

export function clampWidth(width: number): number {
  return Math.min(PANEL_MAX_WIDTH, Math.max(PANEL_MIN_WIDTH, Math.round(width)));
}

/** The collapsed left rail (the legacy `w-9`; `ada-app/src/splitter.rs` reserves the same 36). */
export const LEFT_RAIL_WIDTH = 36;
/**
 * The dock's rail inside the views (`DockRail.tsx`, `w-12` = 48 px): integrated next to the
 * resizable panel group so `fitLayout` and `layoutCenterWidth` deduct its 48 px from the viewport.
 */
export const DOCK_RAIL_WIDTH = 48;
export const CHAT_MIN = 560;
export const CENTER_FLOOR = 480;
export const LEFT_MIN_WIDTH = 200;
/** The widest the sidebar may be (`panel.rs::LEFT_MAX_WIDTH`): the shell refuses anything else. */
export const LEFT_MAX_WIDTH = 520;

export function clampLeftWidth(width: number): number {
  return Math.min(LEFT_MAX_WIDTH, Math.max(LEFT_MIN_WIDTH, Math.round(width)));
}

export interface LayoutDoc {
  leftWidth: number;
  leftCollapsed: boolean;
  rightWidth: number;
  /** User decision: the dock never floats; the chat yields the space it needs. */
  rightFloating: boolean;
}

function initial(): LayoutDoc {
  const stored = snapshot().layoutState;
  return {
    leftWidth: typeof stored?.leftWidth === "number" ? stored.leftWidth : 288,
    leftCollapsed: stored?.leftCollapsed === true,
    rightWidth: typeof snapshot().panelState?.width === "number" ? clampWidth(snapshot().panelState.width) : PANEL_DEFAULT_WIDTH,
    rightFloating: false,
  };
}

/**
 * The panel widths the shell draws the page at (`ada.layout`). The shell owns the dividers: it
 * follows the pointer, sends each width as it moves and stores it on release. The views only draw.
 */
const savedLayout = signal<LayoutDoc>(initial());
export const layoutCompact = signal(compact());
effect(() => {
  const dense = compact();
  untracked(() => {
    if (layoutCompact() !== dense) layoutCompact.set(dense);
  });
});
export const shellLayout = signal<(LayoutDoc & { viewport: number; compact: boolean; open: boolean; surfaceFallback: boolean }) | null>(null);
let dockOpen = () => snapshot().panelState?.active !== null;
let dockWidth = () => initial().rightWidth;

export function configureDock(open: () => boolean, width: () => number): void {
  dockOpen = open;
  dockWidth = width;
}

/** Same geometry as Geometry::fitted and the shell's center_width. */
export function fitLayout(saved: LayoutDoc, width: number, dense: boolean, open: boolean): LayoutDoc {
  const fixed = 4 * (dense ? 8 : 12) + DOCK_RAIL_WIDTH + (saved.leftCollapsed ? LEFT_RAIL_WIDTH : 0);
  const left = saved.leftCollapsed ? 0 : saved.leftWidth;
  const right = open ? saved.rightWidth : 0;
  const excess = left + right - Math.floor(width - fixed - CHAT_MIN);
  const cutLeft = Math.min(Math.max(0, excess), Math.max(0, left - LEFT_MIN_WIDTH));
  const cutRight = Math.min(Math.max(0, excess - cutLeft), Math.max(0, right - PANEL_MIN_WIDTH));
  return { ...saved, leftWidth: saved.leftWidth - cutLeft, rightWidth: saved.rightWidth - cutRight,
    rightFloating: false };
}

export function layout(): LayoutDoc {
  const shell = shellLayout();
  if (shell !== null) {
    if (!shell.surfaceFallback) return { ...shell, rightFloating: false };
    // The old contract fits against the outer window, not the NSH surface.
    // Trim only those events; explicit viewports keep the shell's authority.
    return fitLayout(shell, layoutViewport(), layoutCompact(), dockOpen());
  }
  return fitLayout({ ...savedLayout(), rightWidth: dockWidth() }, windowSize().width, layoutCompact(), dockOpen());
}

export function layoutViewport(): number {
  const shell = shellLayout();
  const surface = windowSize().width;
  if (shell === null) return surface;
  return shell.surfaceFallback && surface > 0 && shell.viewport > 0
    ? Math.min(shell.viewport, surface) : shell.viewport > 0 ? shell.viewport : surface;
}

export function layoutCenterWidth(l: LayoutDoc, width: number, dense: boolean, open: boolean): number {
  return width - 4 * (dense ? 8 : 12) - DOCK_RAIL_WIDTH
    - (l.leftCollapsed ? LEFT_RAIL_WIDTH : l.leftWidth) - (open && !l.rightFloating ? l.rightWidth : 0);
}

/** Host event for the layout. Call once from the root. */
export function connectLayout(): void {
  host.on("ada.snapshot", () => {
    const next = initial();
    const before = savedLayout();
    if (next.leftWidth !== before.leftWidth || next.leftCollapsed !== before.leftCollapsed) savedLayout.set(next);
  });
  host.on<Partial<LayoutDoc> & { viewport?: number }>("ada.layout", (next) => {
    if (typeof next?.leftWidth !== "number" || typeof next.rightWidth !== "number") return;
    if (savedLayout().leftCollapsed !== (next.leftCollapsed === true)) {
      savedLayout.set({ ...savedLayout(), leftCollapsed: next.leftCollapsed === true });
    }
    const received: LayoutDoc = {
      leftWidth: next.leftWidth,
      leftCollapsed: next.leftCollapsed === true,
      rightWidth: next.rightWidth,
      rightFloating: next.rightFloating === true,
    };
    // Older shells send no viewport and fit against the outer window.
    // NSH has a smaller surface because of the decorations: trim there,
    // without reinterpreting events that already declare their viewport or altering stored values.
    shellLayout.set({
      ...received,
      surfaceFallback: typeof next.viewport !== "number",
      viewport: typeof next.viewport === "number" ? next.viewport : windowSize().width,
      compact: layoutCompact(),
      open: dockOpen(),
    });
  });
}

/**
 * Writes to `panel.state` go through the dock's store (`panels.ts`): it knows whether the shell
 * already holds the document, and its answer carries the whole state. Without it (a host-less
 * viewer) the patch is posted as it is.
 */
let stateReporter = (patch: Record<string, unknown>): void => {
  try {
    host.post("ada.panel.state", patch);
  } catch {
    // Keep the local UI usable even when the host is unavailable.
  }
};
export function configurePanelState(report: (patch: Record<string, unknown>) => void): void {
  stateReporter = report;
}
export function reportPanelState(patch: Record<string, unknown>): void {
  stateReporter(patch);
}

/** A native drag of the sidebar's divider ended: the width the person chose is stored (the shell
 * keeps its own limits) and the shell answers with the fitted widths. */
export function setLeftWidth(width: number): void {
  const next = clampLeftWidth(width);
  const changed = savedLayout().leftWidth !== next;
  if (changed) savedLayout.set({ ...savedLayout(), leftWidth: next });
  const shell = shellLayout();
  // The native drag already moved the edge in the core; until the shell answers, its last
  // layout carries the chosen width, like the ones it sends while dragging.
  if (shell !== null && shell.leftWidth !== next) shellLayout.set({ ...shell, leftWidth: next });
  if (changed) reportPanelState({ leftWidth: next });
}

/** The dock's chosen width until the shell answers with the fitted one (`setPanelWidth`). */
export function noteDockWidth(width: number): void {
  const shell = shellLayout();
  if (shell !== null && shell.rightWidth !== width) shellLayout.set({ ...shell, rightWidth: width });
}

/** Show the fold immediately; the shell stores it and reconciles through ada.layout. */
export function toggleLeft(): void {
  const collapsed = !layout().leftCollapsed;
  savedLayout.set({ ...savedLayout(), leftCollapsed: collapsed });
  shellLayout.set(null);
  reportPanelState({ leftCollapsed: collapsed });
}
