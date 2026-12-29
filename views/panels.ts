import { host, signal } from "nsh";
import { PANEL_DEFAULT_WIDTH, clampWidth, configureDock, configurePanelState, connectLayout, layout, layoutCenterWidth, layoutCompact, layoutViewport, noteDockWidth, reportPanelState } from "./layout";
import { DEFAULT_RAIL_IDS } from "./panel-ids";
import { snapshot, t } from "./store";
import type { PanelStateDoc } from "./types";

/** The width range the shell accepts (`ada-app/src/panel.rs`) lives in `layout.ts`, which draws it first. */
export { PANEL_DEFAULT_WIDTH, PANEL_MAX_WIDTH, PANEL_MIN_WIDTH, clampWidth } from "./layout";

/**
 * The dock's right rail (`DockRail.tsx`, `w-12` = 48 px) lives inside the NSH view tree.
 * When closed, the panel body collapses to 0 px while the rail stays 48 px beside it.
 */
export const RAIL_WIDTH = 48;
export const COLLAPSED_RAIL_WIDTH = 0;

/**
 * The width the screens have between the sidebar and the dock: the viewport less four density
 * pads, the sidebar and the open panel's body. The shell fits the panels to the window
 * (`ada-app/src/splitter.rs`) and sends the fitted widths; a screen reflows by this width, never
 * by the window's.
 */
export function centerWidth(): number {
  return layoutCenterWidth(layout(), layoutViewport(), layoutCompact(), panelState().active !== null);
}

/**
 * The dock as the shell stored it (`panel.state`). The host's rail opens and closes panels and
 * applies the state; the views draw the body of whatever id it sends, and none when it sends none.
 */
function parseOrder(value: unknown): string[] | undefined {
  if (!Array.isArray(value)) return undefined;
  const order: string[] = [];
  for (const id of value) {
    if (typeof id === "string" && !order.includes(id)) order.push(id);
  }
  return order.length > 0 ? order : undefined;
}

function initial(): PanelStateDoc {
  const snap = snapshot();
  const stored = snap.panelState;
  const order = parseOrder(stored?.order);
  const storedPinned = Array.isArray(stored?.pinned) ? stored.pinned.filter((id) => typeof id === "string") : [];
  const pinned = snap.panelStored === false && storedPinned.length === 0 ? [...DEFAULT_RAIL_IDS] : storedPinned;
  return {
    active: typeof stored?.active === "string" ? stored.active : null,
    width: typeof stored?.width === "number" ? clampWidth(stored.width) : PANEL_DEFAULT_WIDTH,
    pinned,
    ...(order === undefined ? {} : { order }),
    ...(typeof stored?.railVersion === "number" ? { railVersion: stored.railVersion } : {}),
  };
}

export const panelState = signal<PanelStateDoc>(initial());
let lastActivePanel: string | null = initial().active;
configureDock(() => panelState().active !== null, () => panelState().width);
/** The last thing the shell refused or failed to store, shown in the dock header. */
export const panelError = signal<string | null>(null);

/**
 * Every write to `panel.state` goes through here. The views never invent a panel the shell's
 * document does not have, so each post is the change itself.
 */
configurePanelState((patch) => {
  try {
    host.post("ada.panel.state", patch);
  } catch {
    panelError.set(t("panelNotSaved"));
  }
});

const leaveHooks = new Map<string, () => void>();

/** Panels register what to forget when they are left unpinned (pinned panels keep their state). */
export function onPanelLeave(id: string, reset: () => void): void {
  leaveHooks.set(id, reset);
}

function commit(patch: Partial<PanelStateDoc>): void {
  const before = panelState();
  const next = { ...before, ...patch };
  panelState.set(next);
  if (before.active !== null && next.active !== before.active && !next.pinned.includes(before.active)) {
    leaveHooks.get(before.active)?.();
  }
  panelError.set(null);
  try {
    if (next.active !== before.active) host.post("ada.layout.report", { dock: true, open: next.active !== null });
  } catch {
    // The dock's own report is best effort; the state below is what stores it.
  }
  reportPanelState(patch);
}

/**
 * Opens a panel body. Opening never pins by itself: an unpinned panel shows on the rail as the
 * active panel while it is open, and leaves again when another panel opens or it is closed.
 */
export function openPanel(id: string): void {
  lastActivePanel = id;
  const current = panelState();
  if (current.active === id) return;
  commit({ active: id });
}

/** The header's cross: the body leaves and the shell closes the panel it owns. */
export function closePanel(): void {
  if (panelState().active !== null) {
    lastActivePanel = panelState().active;
    commit({ active: null });
  }
}

/** Ctrl/Cmd+Shift+B: toggles the right dock open or closed, restoring the last active or pinned panel. */
export function togglePanel(): void {
  const current = panelState().active;
  if (current !== null) {
    closePanel();
  } else {
    openPanel(lastActivePanel ?? panelState().pinned[0] ?? "task-plan");
  }
}

/** Toggles whether `id` is pinned on the right rail; unpinning the active panel closes it too. */
export function togglePin(id: string): void {
  const state = panelState();
  const has = state.pinned.includes(id);
  const pinned = has ? state.pinned.filter((item) => item !== id) : [...state.pinned, id];
  const close = has && state.active === id;
  commit({ pinned, ...(close ? { active: null } : {}) });
}

/** Pins or unpins `id` on the right rail (toggles when `pinned` is omitted); unpinning the active panel closes it. */
export function pinPanel(id: string, pinned?: boolean): void {
  const state = panelState();
  const has = state.pinned.includes(id);
  const want = pinned ?? !has;
  if (want === has) return;
  const close = !want && state.active === id;
  commit({ pinned: want ? [...state.pinned, id] : state.pinned.filter((item) => item !== id), ...(close ? { active: null } : {}) });
}

export function setPanelWidth(width: number): void {
  const next = clampWidth(width);
  if (next === layout().rightWidth) return;
  commit({ width: next });
  // The view already moved the edge in the core; the chat reflows without waiting for the shell.
  noteDockWidth(next);
}

/** Persists the custom rail order after a drag or a menu move. */
export function setPanelOrder(order: readonly string[]): void {
  const ids: string[] = [];
  for (const id of order) {
    if (typeof id === "string" && !ids.includes(id)) ids.push(id);
  }
  commit({ order: ids });
}

interface Pending {
  resolve: (data: unknown) => void;
  reject: (error: Error) => void;
}

const pending = new Map<number, Pending>();
let nextRequest = 1;

/**
 * One file operation of the Notes or Work panel. The shell does the I/O and answers with an
 * `ada.panel.reply` that names the same `rid`; a refusal rejects with the shell's own text.
 */
export function panelCall<T>(area: "notes" | "work", op: string, args: Record<string, unknown>): Promise<T> {
  const rid = nextRequest++;
  return new Promise<T>((resolve, reject) => {
    pending.set(rid, { resolve: (data) => resolve(data as T), reject });
    try {
      host.post(`ada.panel.${area}`, { rid, op, ...args });
    } catch {
      pending.delete(rid);
      reject(new Error(t("panelNoHost")));
      return;
    }
    setTimeout(() => {
      if (pending.delete(rid)) reject(new Error(t("panelNoAnswer")));
    }, 10_000);
  });
}

/** Host events for the dock. Call once from the root. */
export function connectPanels(): void {
  connectLayout();
  // The shell places the native dividers and owns the rail; whether a panel body is on screen is
  // still reported once, because it is what the dividers fit the surface to.
  try {
    host.post("ada.layout.report", { dock: true, open: panelState().active !== null });
  } catch {
    // No host: no dividers either.
  }
  host.on<{ ok?: unknown; state?: Partial<PanelStateDoc>; error?: unknown }>("ada.panel.state", (data) => {
    if (data?.state !== undefined && data.state !== null) {
      const state = data.state;
      const before = panelState();
      const order = Array.isArray(state.order) ? parseOrder(state.order) : before.order;
      const railVersion = typeof state.railVersion === "number" ? state.railVersion : before.railVersion;
      const next: PanelStateDoc = {
        active: typeof state.active === "string" ? state.active : null,
        width: typeof state.width === "number" ? clampWidth(state.width) : PANEL_DEFAULT_WIDTH,
        pinned: Array.isArray(state.pinned) ? state.pinned : [],
        ...(order === undefined ? {} : { order }),
        ...(railVersion === undefined ? {} : { railVersion }),
      };
      panelState.set(next);
      if (next.active !== null) lastActivePanel = next.active;
      // The host opened another panel: an unpinned one forgets its filters, as when the rail did it.
      if (before.active !== null && next.active !== before.active && !next.pinned.includes(before.active)) {
        leaveHooks.get(before.active)?.();
      }
    }
    panelError.set(data?.ok === false && typeof data.error === "string" ? data.error : null);
  });
  host.on<{ rid?: unknown; ok?: unknown; data?: unknown; error?: unknown }>("ada.panel.reply", (reply) => {
    const rid = typeof reply?.rid === "number" ? reply.rid : -1;
    const waiting = pending.get(rid);
    if (waiting === undefined) return;
    pending.delete(rid);
    if (reply.ok === true) waiting.resolve(reply.data);
    else waiting.reject(new Error(typeof reply.error === "string" ? reply.error : t("panelNoAnswer")));
  });
}
