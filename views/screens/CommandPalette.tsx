import { effect, signal, Text, View } from "nsh";
import { Command, Dialog, type CommandEntry, type CommandItem } from "nsh/base";
import { GLYPH_SIZE, Glyph } from "../glyph";
import { DEFAULT_RAIL_IDS, allPanels, type RailPanelEntry } from "../panel-defs";
import {
  SETTINGS_TOP_SECTIONS,
  go,
  openProjectCreate,
  openProjectPanel,
  openStudio,
  openTaskView,
  selectProject,
  settingsSection,
  snapshot,
  t,
  viewerUiKitMode,
} from "../store";
import { round } from "../ui/kit";
import { shortcutLabel } from "../ui/keys";

const SECTION_KEYS: Partial<Record<string, string>> = {
  builder: "builder.tab.build",
  motores: "models.models",
  projects: "settings.tab.projects",
  sessions: "settings.tab.sessions",
  specialist: "builder.backend",
};

const cap = (id: string): string => `${id[0].toUpperCase()}${id.slice(1)}`;
const sectionLabel = (id: string): string => (id === "debug" ? t("secDebug") : t(SECTION_KEYS[id] ?? `sec${cap(id)}`));

const PANEL_KEYWORDS: Partial<Record<string, string[]>> = {
  usage: ["usage", "quotas", "spend", "cost", "monitor"],
  system: ["system", "cpu", "gpu", "memory", "monitor"],
  "task-log": ["task-log", "logs", "events", "monitor"],
};

function panelKeywords(id: string): string[] {
  return PANEL_KEYWORDS[id] ?? [id];
}

export const commandPaletteOpen = signal(false);

export function openCommandPalette(): void {
  commandPaletteOpen.set(true);
}

export function closeCommandPalette(): void {
  commandPaletteOpen.set(false);
}

export function toggleCommandPalette(): void {
  commandPaletteOpen.set(!commandPaletteOpen());
}

/**
 * Global quick-jump palette over native `Dialog` + `Command` (`Ctrl+K` / `Cmd+K` or titlebar button):
 * jumps directly to screens, projects, open tasks, Settings sections, and dock panels.
 */
export function CommandPalette() {
  const query = signal("");

  effect(() => {
    if (!commandPaletteOpen()) return;
    query.set("");
  });

  const items = (): CommandItem[] => {
    const snap = snapshot();
    const list: CommandItem[] = [
      { id: "screen:projects", label: t("nav.projects"), group: t("common.open"), keywords: ["projects", "workspace"] },
      { id: "screen:new-project", label: t("nav.newProject"), group: t("common.open"), shortcut: "mod+n", keywords: ["new", "project", "create"] },
      { id: "screen:studio", label: t("ux.v2.nav.studio"), group: t("common.open"), keywords: ["studio", "assets", "create", "uikit", "media", "examples"] },
      { id: "screen:settings", label: t("nav.settings"), group: t("common.open"), shortcut: "mod+,", keywords: ["settings", "preferences"] },
      { id: "studio:create", label: t("work.create"), group: t("ux.v2.nav.studio"), keywords: ["studio", "create", "generate", "assets"] },
      { id: "studio:uikit", label: t("ux.v2.studio.tab.uikit"), group: t("ux.v2.nav.studio"), keywords: ["studio", "uikit", "ui", "kit", "tokens"] },
      { id: "studio:media", label: t("ux.v2.studio.tab.media"), group: t("ux.v2.nav.studio"), keywords: ["studio", "media", "viewer", "slice"] },
      { id: "studio:examples", label: t("asset.examples"), group: t("ux.v2.nav.studio"), keywords: ["studio", "examples", "explore", "gallery"] },
    ];

    for (const project of snap.projects) {
      list.push({
        id: `project:${project.id}`,
        label: project.name,
        group: t("nav.projects"),
        keywords: [project.id, project.goal, project.provider],
      });
    }

    for (const task of snap.tasks) {
      if (task.archived) continue;
      const title = task.title || task.request.split("\n")[0].slice(0, 80) || task.id;
      list.push({
        id: `task:${task.id}`,
        label: title,
        group: t("settings.shortcuts.group.tasks"),
        keywords: [task.id, task.state],
      });
    }

    for (const top of SETTINGS_TOP_SECTIONS) {
      for (const tabId of top.tabs) {
        list.push({
          id: `settings:${tabId}`,
          label: sectionLabel(tabId),
          group: t("nav.settings"),
          keywords: [tabId, top.id, sectionLabel(top.id)],
        });
      }
    }

    const panelsById = new Map(allPanels().map((entry) => [entry.id, entry]));
    const orderedPanels: RailPanelEntry[] = [];
    const seenPanels = new Set<string>();
    for (const id of DEFAULT_RAIL_IDS) {
      const entry = panelsById.get(id);
      if (entry !== undefined && !seenPanels.has(id)) {
        seenPanels.add(id);
        orderedPanels.push(entry);
      }
    }
    for (const entry of panelsById.values()) {
      if (!seenPanels.has(entry.id)) {
        seenPanels.add(entry.id);
        orderedPanels.push(entry);
      }
    }

    for (const entry of orderedPanels) {
      list.push({
        id: `panel:${entry.id}`,
        label: entry.title,
        group: t("plugins.panelLabel"),
        keywords: panelKeywords(entry.id),
      });
    }

    return list;
  };

  const runItem = (id: string): void => {
    closeCommandPalette();
    if (id === "screen:projects") {
      go("projects");
      return;
    }
    if (id === "screen:new-project") {
      go("projects");
      openProjectCreate();
      return;
    }
    if (id === "screen:studio") {
      openStudio();
      return;
    }
    if (id === "screen:settings") {
      go("settings");
      return;
    }
    if (id === "studio:uikit") {
      viewerUiKitMode.set(true);
      openStudio("media");
      return;
    }
    if (id === "studio:create" || id === "studio:media" || id === "studio:examples") {
      openStudio(id.slice("studio:".length) as "create" | "media" | "examples");
      return;
    }
    if (id.startsWith("project:")) {
      selectProject(id.slice("project:".length));
      go("projects");
      return;
    }
    if (id.startsWith("task:")) {
      openTaskView(id.slice("task:".length));
      return;
    }
    if (id.startsWith("settings:")) {
      settingsSection.set(id.slice("settings:".length));
      go("settings");
      return;
    }
    if (id.startsWith("panel:")) {
      openProjectPanel(id.slice("panel:".length));
    }
  };

  const renderItem = (entry: CommandEntry) => (
    <View class="min-w-0 flex-1 flex-row items-center justify-between gap-3">
      <Text class="line-clamp-1 min-w-0 flex-1 text-sm text-foreground">{entry.label}</Text>
      {entry.shortcutLabel ? (
        <Text class={`shrink-0 border border-border/80 bg-muted/60 px-1.5 py-0.5 font-mono text-xs text-muted-foreground ${round("control")}`}>
          {entry.shortcut ? shortcutLabel(entry.shortcut) : entry.shortcutLabel}
        </Text>
      ) : null}
    </View>
  );

  return (
    <Dialog
      open={commandPaletteOpen()}
      accessibilityLabel="command-palette"
      animation="fade"
      closeOnEscape
      closeOnBackdropPress
      class="absolute inset-0 flex-col"
      style={{ width: "100%", height: "100%" }}
      backdropStyle={{ backgroundColor: "transparent" }}
      onCancel={closeCommandPalette}
      onOpenChange={(event) => {
        if (!event.open) closeCommandPalette();
      }}
    >
      <View
        testID="command-palette-backdrop"
        accessibilityLabel="command-palette-backdrop"
        onPress={closeCommandPalette}
        class="absolute inset-0 bg-background/70"
      />
      <View class="min-h-0 min-w-0 flex-1 flex-col items-center px-4 pt-16" style={{ pointerEvents: "box-none" }}>
        <View
          onPress={() => {}}
          class={`w-full max-w-xl overflow-hidden border border-border bg-popover text-popover-foreground shadow-lg ${round("surface")}`}
        >
          <Command
            items={items()}
            query={query()}
            onQueryChange={(event) => query.set(event.query)}
            searchable
            filterable
            autoFocus
            placeholder={t("nav.search")}
            accessibilityLabel="command-palette-list"
            searchAccessibilityLabel="command-palette-search"
            searchBarClass="flex-row items-center gap-2 border-b border-border/80 bg-background/60 px-3 py-2.5"
            searchClass="min-w-0 flex-1 bg-transparent text-sm text-foreground"
            searchPrefix={<Glyph name="Search" size={GLYPH_SIZE.nav} tone="neutral" />}
            searchSuffix={
              <Text class={`shrink-0 border border-border/80 bg-muted/60 px-1.5 py-0.5 font-mono text-xs text-muted-foreground ${round("control")}`}>
                {shortcutLabel({ key: "escape" })}
              </Text>
            }
            listClass="max-h-96 p-1.5"
            groupClass="px-2.5 pt-2 pb-1 text-xs font-medium uppercase tracking-wide text-muted-foreground"
            separatorClass="my-1 h-px bg-border/60"
            itemClass={`group flex-row items-center gap-2 px-2.5 py-2 text-sm text-foreground hover:bg-accent focus:bg-accent ${round("control")}`}
            renderItem={renderItem}
            empty={
              <View class="items-center py-8">
                <Text class="text-xs text-muted-foreground">{t("common.noResults")}</Text>
              </View>
            }
            onSelect={({ id }) => runItem(id)}
            onCancel={closeCommandPalette}
          />
        </View>
      </View>
    </Dialog>
  );
}
