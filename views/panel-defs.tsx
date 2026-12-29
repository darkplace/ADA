import type { JSX } from "nsh";
import { panelTone, type GlyphTone } from "./glyph";
import type { IconName } from "./icons";
import { pluginBody, pluginFace } from "./plugin-panels";
import { Log, System, Usage } from "./screens/panels/Basics";
import { Browser } from "./screens/panels/Browser";
import { Builder } from "./screens/panels/Builder";
import { Delegations } from "./screens/panels/Delegations";
import { Errands } from "./screens/panels/Errands";
import { Game } from "./screens/panels/Game";
import { Generate } from "./screens/panels/Generate";
import { NeedsYou } from "./screens/panels/NeedsYou";
import { Notes } from "./screens/panels/Notes";
import { Plan } from "./screens/panels/Plan";
import { Quality } from "./screens/panels/Quality";
import { Recap } from "./screens/panels/Recap";
import { Render } from "./screens/panels/Render";
import { Sculta } from "./screens/panels/Sculta";
import { Terminal } from "./screens/panels/Terminal";
import { Viewer } from "./screens/panels/Viewer";
import { Work } from "./screens/panels/Work";
import { snapshot, t } from "./store";

/**
 * The bodies of the dock. The chrome (rail, tabs, width, pin) lives in the host: a view draws only
 * the body of the panel the shell has open (`panel.state`) and its header. `id` is the id the
 * shell stores, so a plugin's is `plugin:<token>` and is resolved by that prefix.
 */
interface PanelBody {
  /** A literal brand title, used instead of `titleKey` (for example Sculta). */
  title?: string;
  /** The key of the title in the string table. */
  titleKey: string;
  /** A Lucide mark from `icons.ts`, for the header chip. */
  icon: IconName;
  render: () => JSX.Element;
}

const panelTitle = (def: PanelBody): string => def.title ?? t(def.titleKey);

/** The built-in ids in the legacy rail order (the host's registry is what draws the rail). */
export const PANEL_IDS: readonly string[] = [
  "browser",
  "terminal",
  "notes",
  "work",
  "errands",
  "generate",
  "render",
  "game",
  "sculta",
  "builder",
  "viewer",
  "task-plan",
  "task-delegations",
  "task-quality",
  "task-recap",
  "task-log",
  "usage",
  "system",
  "needs-you",
];

/** The built-in bodies and the Lucide marks of their header chips. */
const BUILTIN_BODIES: Record<string, PanelBody> = {
  browser: { titleKey: "panelBrowser", icon: "Globe", render: () => <Browser /> },
  terminal: { titleKey: "panel.terminal", icon: "SquareTerminal", render: () => <Terminal /> },
  notes: { titleKey: "panelNotes", icon: "StickyNote", render: () => <Notes /> },
  work: { titleKey: "tui.section.files", icon: "FolderTree", render: () => <Work /> },
  errands: { titleKey: "errands.title", icon: "ListTodo", render: () => <Errands /> },
  generate: { titleKey: "panelGenerate", icon: "Wand2", render: () => <Generate /> },
  render: { titleKey: "render.title", icon: "MonitorPlay", render: () => <Render /> },
  game: { titleKey: "builder.destination.Games", icon: "Target", render: () => <Game /> },
  sculta: { title: "Sculta", titleKey: "", icon: "Boxes", render: () => <Sculta /> },
  builder: { titleKey: "builder.tab.build", icon: "Hammer", render: () => <Builder /> },
  viewer: { titleKey: "panelViewer", icon: "Images", render: () => <Viewer /> },
  "task-plan": { titleKey: "task.progress", icon: "ListTodo", render: () => <Plan /> },
  "task-delegations": { titleKey: "panelDelegations", icon: "Users", render: () => <Delegations /> },
  "task-quality": { titleKey: "ux.rebuild.metrics", icon: "Gauge", render: () => <Quality /> },
  "task-recap": { titleKey: "panel.recap", icon: "Sparkles", render: () => <Recap /> },
  "task-log": { titleKey: "panelLog", icon: "ScrollText", render: () => <Log /> },
  usage: { titleKey: "panelUsage", icon: "Wallet", render: () => <Usage /> },
  system: { titleKey: "panelSystem", icon: "Activity", render: () => <System /> },
  "needs-you": { titleKey: "builder.status.needs_you", icon: "ShieldAlert", render: () => <NeedsYou /> },
};

/**
 * The body of the panel the shell has open: a built-in by id, a plugin panel by its `plugin:`
 * prefix. `null` means no panel is open, so no body is drawn; an id this build does not know
 * draws none either, never an invented one.
 */
export function bodyFor(id: string | null): JSX.Element | null {
  if (id === null) return null;
  const builtin = BUILTIN_BODIES[id];
  return builtin === undefined ? pluginBody(id) : builtin.render();
}

/** Whether an id names a body this build can draw: one of the built-ins or any `plugin:` panel. */
export function panelExists(id: string): boolean {
  return BUILTIN_BODIES[id] !== undefined || id.startsWith("plugin:");
}

/** What the header of a panel shows: its title, the mark of its chip and that mark's tone. */
export interface PanelFace {
  title: string;
  icon: IconName;
  tone: GlyphTone;
}

export { DEFAULT_RAIL_IDS } from "./panel-ids";

export type PanelGroup = "task" | "tools" | "system" | "plugins";

export interface RailPanelEntry {
  id: string;
  title: string;
  icon: IconName;
  tone: GlyphTone;
  group: PanelGroup;
}

const PANEL_GROUPS: Record<string, PanelGroup> = {
  "task-plan": "task",
  "task-delegations": "task",
  "task-quality": "task",
  "task-recap": "task",
  "task-log": "task",
  "needs-you": "task",
  browser: "tools",
  terminal: "tools",
  notes: "tools",
  work: "tools",
  errands: "tools",
  generate: "tools",
  render: "tools",
  game: "tools",
  sculta: "tools",
  builder: "tools",
  viewer: "tools",
  usage: "system",
  system: "system",
};

/**
 * The header of the open panel. A built-in takes its title from the string table and its tone from
 * `glyph.ts`; a plugin panel takes both from its manifest. `null` when there is no such panel.
 */
export function panelFace(id: string | null): PanelFace | null {
  if (id === null) return null;
  const builtin = BUILTIN_BODIES[id];
  if (builtin === undefined) return pluginFace(id);
  return { title: panelTitle(builtin), icon: builtin.icon, tone: panelTone(id) };
}

/** All available dock panels (built-ins plus active plugin panels), tagged with their group. */
export function allPanels(): RailPanelEntry[] {
  const entries: RailPanelEntry[] = PANEL_IDS.map((id) => {
    const def = BUILTIN_BODIES[id]!;
    return {
      id,
      title: panelTitle(def),
      icon: def.icon,
      tone: panelTone(id),
      group: PANEL_GROUPS[id] ?? "tools",
    };
  });
  for (const plugin of snapshot().plugins ?? []) {
    if (!plugin.enabled || plugin.panel === undefined) continue;
    const id = `plugin:${plugin.id}`;
    const face = pluginFace(id);
    if (face === null) continue;
    entries.push({
      id,
      title: face.title,
      icon: face.icon,
      tone: face.tone,
      group: "plugins",
    });
  }
  return entries;
}

/** Whether `id` is pinned on the rail. */
export function isPanelPinned(pinned: readonly string[], id: string): boolean {
  return pinned.includes(id);
}

/** The panels shown on the right rail: pinned panels plus the active panel, in the custom `order` or the default grouped order. */
export function railPanels(pinned: readonly string[], active: string | null, order: readonly string[] = []): RailPanelEntry[] {
  const all = allPanels();
  const available = new Map(all.map((entry) => [entry.id, entry]));
  const defaultIndex = new Map(all.map((entry, index) => [entry.id, index]));
  const ids: string[] = [];
  const push = (id: string | null) => {
    if (id !== null && available.has(id) && !ids.includes(id)) ids.push(id);
  };
  for (const id of pinned) push(id);
  push(active);
  const rank = new Map(order.map((id, index) => [id, index]));
  const groupRank: Record<PanelGroup, number> = { task: 0, tools: 1, system: 2, plugins: 3 };
  const fallback = (id: string): number => {
    const entry = available.get(id)!;
    return groupRank[entry.group] * 100_000 + (defaultIndex.get(id) ?? 0);
  };
  return ids
    .slice()
    .sort((a, b) => {
      const ra = rank.get(a);
      const rb = rank.get(b);
      if (ra !== undefined && rb !== undefined) return ra - rb;
      if (ra !== undefined) return -1;
      if (rb !== undefined) return 1;
      return fallback(a) - fallback(b);
    })
    .map((id) => available.get(id)!);
}
