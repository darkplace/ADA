import { computed, effect, host, keymap, reduceMotion, setColorScheme, setTheme, signal, untracked } from "nsh";
import { Scrollbar } from "nsh/base";
import { localizedText } from "./i18n";
import { terminalStack, uiStack } from "./ui/fonts";
import type {
  AppProjectKind,
  Asset,
  ChainTarget,
  Choices,
  CredentialSource,
  CredentialState,
  IntegrationActionResult,
  IntegrationStatus,
  Lang,
  ModelCaps,
  ModelRoute,
  Mutation,
  Project,
  Provider,
  QualitySummary,
  Screen,
  SettingsChoices,
  SettingsDoc,
  Snapshot,
  StateReport,
  StudioSection,
  Task,
} from "./types";

const SCREENS: Screen[] = ["explore", "studio", "projects", "tasks", "task", "settings"];

function isScreen(value: unknown): value is Screen {
  return typeof value === "string" && (SCREENS as string[]).includes(value);
}

export const LANG_ORDER: Lang[] = ["en", "es", "ca", "fr", "pt", "de", "it", "zh", "ja", "ko", "ar", "uk", "ru", "hi"];

export function isLang(value: unknown): value is Lang {
  return typeof value === "string" && (LANG_ORDER as readonly string[]).includes(value);
}

const NO_CHOICES: Choices = {
  goals: [],
  targetKinds: [],
  providers: [],
  specialistRuntimes: [],
  specialistEfforts: [],
  permissionModes: [],
  permissionDefault: "",
  limits: { name: 200, title: 80, model: 200, text: 32768 },
};

const NO_SETTINGS_CHOICES: SettingsChoices = {
  themes: [],
  languages: [],
  uiFontSizes: [],
  uiFonts: [],
  terminalFonts: [],
  monoFonts: [],
  densities: [],
  updateChannels: [],
  codeSandboxes: [],
  followUps: [],
  retentionActions: [],
  permissionModes: [],
  budgetProviders: [],
  cornerRadius: { min: 0, max: 16, default: 12 },
  ranges: {},
};

/** An empty snapshot: only shown if the shell started the app without data. */
const EMPTY: Snapshot = {
  detection: null,
  providers: [],
  selectedProvider: "",
  selectedModel: "",
  keyringStatus: { backend: "secret-service", available: false, error: "No keyring status was passed." },
  revision: 0,
  appVersion: "",
  dataDir: "",
  databasePath: "",
  schemaVersion: null,
  import: { status: "unavailable", text: "" },
  notices: ["ADA could not read its data."],
  catalog: { total: 0, skipped: 0, sections: [], kinds: [] },
  assets: [],
  examplesDir: "",
  panelState: { active: null, width: 360, pinned: [] },
  panelStored: false,
  projects: [],
  tasks: [],
  analyses: [],
  unknowns: [],
  choices: NO_CHOICES,
  settings: {},
  settingsStored: false,
  settingsChoices: NO_SETTINGS_CHOICES,
  locale: "en",
  openTask: null,
};

const params = host.params as {
  snapshot?: Snapshot;
  screen?: unknown;
  locale?: unknown;
  /** Opens Settings on this section (a deep link; the default is General). */
  settingsSection?: unknown;
  /** Opens this task when `screen` is `task` (a deep link or a restored window). */
  openTaskId?: unknown;
};

// Keeps the references of JSON subtrees that did not change. A new
// revision must not invalidate lists, selections or Settings derivations.
function shareJson<T>(before: T, after: T): T {
  if (before === after) return before;
  if (before === null || after === null || typeof before !== "object" || typeof after !== "object") return after;
  if (Array.isArray(before) !== Array.isArray(after)) return after;
  const old = before as Record<string, unknown>;
  const next = after as Record<string, unknown>;
  const keys = Object.keys(next);
  let same = Object.keys(old).length === keys.length;
  const result: Record<string, unknown> = Array.isArray(after) ? [] as unknown as Record<string, unknown> : {};
  for (const key of keys) {
    result[key] = shareJson(old[key], next[key]);
    if (!Object.prototype.hasOwnProperty.call(old, key) || result[key] !== old[key]) same = false;
  }
  return same ? before : result as T;
}

export const snapshot = signal<Snapshot>(params.snapshot ?? EMPTY);
/** Platform detection as the snapshot carries it: `undefined` in an old shell, `null` while probing. */
export const detection = computed(() => snapshot().detection);
export const screen = signal<Screen>(isScreen(params.screen) ? params.screen : "projects");
export const studioSection = signal<StudioSection>("create");
export const viewerUiKitMode = signal(false);
export const lang = signal<Lang>(isLang(params.locale) ? params.locale : "en");

/** Explore's selection: the manifest section and group the gallery shows (`null` is All). */
export const section = signal<string | null>(null);
export const group = signal<string | null>(null);
/** The asset whose detail dialog is open in Explore. */
export const selectedAssetId = signal<string | null>(null);
export const selectedProjectId = signal<string | null>(
  (params.snapshot ?? EMPTY).projects[0]?.id ?? null,
);
export const selectedTaskId = signal<string | null>(null);

// ---- The workbench: open task tabs and the shell's window chrome ------------------------------

/** The tasks open as tabs above the screen, in the order they were opened (the legacy `TaskTabs`). */
export const taskTabs = signal<string[]>([]);
/** The task whose title is being renamed in the sidebar, so Escape can cancel it before anything else. */
export const renamingTask = signal<string | null>(null);
/**
 * The NSH updater found a newer release. The sidebar Download icon beside Settings is drawn only
 * when it is true and opens About > Updates.
 */
export const updateAvailable = signal(false);

/** The active tab of Settings > About: info, credits or updates (the sidebar update icon opens updates). */
export const aboutTab = signal<string>("info");
/**
 * What the compositor granted for decorations (`ada.window.chrome`, L1-host): `server` means the
 * system already draws the title bar and the views hide theirs; `null` (an old host or a test)
 * keeps the bar on screen, as before.
 */
export const windowDecorations = signal<"client" | "server" | null>(null);

function bootOpenTask(): void {
  if (screen() !== "task") return;
  const asked = typeof params.openTaskId === "string" && params.openTaskId !== "" ? params.openTaskId : null;
  const id = asked ?? snapshot().openTask?.id ?? null;
  const task = id === null ? undefined : snapshot().tasks.find((row) => row.id === id);
  if (task === undefined) {
    screen.set("tasks");
    return;
  }
  selectedProjectId.set(task.projectId);
  selectedTaskId.set(task.id);
  taskTabs.set([task.id]);
}

bootOpenTask();

export const t = (key: string, context?: string): string => localizedText(lang(), key, context);

// ---- Provider/model pair rule ----------------------------------------------------------------
//
// One compatibility rule shared with the host: open-catalog providers accept any bounded typed id;
// closed providers with a known real catalog only accept one of its models; an unknown catalog
// tolerates a bounded id until a refresh makes it authoritative. No model is ever guessed.

export const MODEL_MAX_CHARS = 200;

/** Model ids detected by `ada.provider.models`, keyed by provider id. */
export const providerModelsMap = signal<Record<string, string[]>>({});

/** Whether a provider row accepts a typed model outside its detected list (unknown -> closed). */
export function providerOpenCatalog(providerId: string): boolean {
  const id = providerId.trim();
  if (id === "") return false;
  return snapshot().providers.find((provider) => provider.id === id)?.openCatalog === true;
}

function pairModelValidIn(snap: Snapshot, providerId: string, model: string): boolean {
  const id = providerId.trim();
  const chosen = model.trim();
  if (id === "" || chosen === "" || chosen.length > MODEL_MAX_CHARS) return false;
  const row = snap.providers.find((provider) => provider.id === id);
  if (row?.openCatalog === true) return true;
  const known = new Set<string>();
  for (const entry of row?.models ?? []) {
    const value = entry.trim();
    if (value !== "") known.add(value);
  }
  for (const entry of providerModelsMap()[id] ?? []) {
    const value = entry.trim();
    if (value !== "") known.add(value);
  }
  return known.size === 0 ? true : known.has(chosen);
}

/** Whether `model` is bounded non-empty and belongs to `providerId` under the pair rule. */
export function pairModelValid(providerId: string, model: string): boolean {
  return pairModelValidIn(snapshot(), providerId, model);
}

/** The pair as shown: an incoherent model half becomes the honest empty model. */
export function pairForDisplay(providerId: string, model: string): { provider: string; model: string } {
  return { provider: providerId, model: pairModelValid(providerId, model) ? model : "" };
}

/** The provider a task inherits when it sets none: its project's provider, else the saved selection. */
export function inheritedTaskProvider(projectId: string | null): string {
  const project = projectId === null ? undefined : snapshot().projects.find((row) => row.id === projectId);
  const fromProject = (project?.provider ?? "").trim();
  return fromProject !== "" ? fromProject : snapshot().selectedProvider;
}

/** Case-insensitive search over title, section, kind, status and model, plus exact section/kind (the Viewer panel's filter). */
export function filterAssets(
  assets: readonly Asset[],
  needle: string,
  sectionFilter: string | null,
  kindFilter: string | null,
): Asset[] {
  const q = needle.trim().toLowerCase();
  return assets.filter(
    (a) =>
      (sectionFilter === null || a.section === sectionFilter) &&
      (kindFilter === null || a.kind === kindFilter) &&
      (q === "" ||
        [a.title, a.section, a.kind, a.status, a.model ?? ""].some((s) =>
          s.toLowerCase().includes(q),
        )),
  );
}

/**
 * What Explore lists, as the Electron gallery does: the finished pieces, with the panorama sources
 * left out (the gallery shows their reconstructed flythroughs).
 */
export function isListed(asset: Asset): boolean {
  return asset.status === "done" && asset.group !== "panoramas";
}

export const listedAssets = computed(() => snapshot().assets.filter(isListed));

/** The listed assets of the selected section and group. */
export const visibleAssets = computed(() =>
  listedAssets().filter((a) => (section() === null || a.section === section()) && (group() === null || a.group === group())),
);

/** Selects a section (or All with `null`); its groups start unselected. */
export function chooseSection(id: string | null): void {
  section.set(id);
  group.set(null);
}

/** Selects one group of a section. */
export function chooseGroup(sectionId: string, groupId: string): void {
  section.set(sectionId);
  group.set(groupId);
}

/** Puts the keyboard focus back on the card that opened the detail. */
let returnFocus: (() => void) | null = null;

/** Opens the detail dialog of one asset. `back` focuses the control that opened it, for when it closes. */
export function openAsset(id: string, back: (() => void) | null = null): void {
  if (selectedAssetId() === null) returnFocus = back;
  selectedAssetId.set(id);
}

/** Closes the detail dialog (Escape, its button or a press outside it) and restores the focus. */
export function closeAsset(): void {
  if (selectedAssetId() === null) return;
  selectedAssetId.set(null);
  const back = returnFocus;
  returnFocus = null;
  try {
    back?.();
  } catch {
    // The card scrolled out of the list: nothing to focus.
  }
}

export const selectedAsset = computed<Asset | null>(
  () => snapshot().assets.find((a) => a.id === selectedAssetId()) ?? null,
);

export const selectedProject = computed<Project | null>(
  () => snapshot().projects.find((p) => p.id === selectedProjectId()) ?? null,
);

export const projectTasks = computed<Task[]>(() =>
  snapshot().tasks.filter((task) => task.projectId === selectedProjectId()),
);

export const selectedTask = computed<Task | null>(
  () => projectTasks().find((task) => task.id === selectedTaskId()) ?? null,
);

// ---- Optimistic agent choice ---------------------------------------------------------------
// The composer shows the chosen provider/model at once; the shell's snapshot (or a rejected
// `ada.mutation`) reconciles it with what was really stored. Keyed by `task:<id>` / `project:<id>`.

export type AgentKind = "task" | "project";
export interface PendingAgent {
  provider: string;
  model: string;
}

export const pendingAgents = signal<Record<string, PendingAgent>>({});
const agentKey = (kind: AgentKind, id: string): string => `${kind}:${id}`;

export function pendingAgent(kind: AgentKind, id: string): PendingAgent | null {
  return pendingAgents()[agentKey(kind, id)] ?? null;
}

export function setPendingAgent(kind: AgentKind, id: string, provider: string, model: string): void {
  pendingAgents.set({ ...pendingAgents(), [agentKey(kind, id)]: { provider, model } });
}

export function clearPendingAgent(kind: AgentKind, id: string): void {
  const key = agentKey(kind, id);
  const current = pendingAgents();
  if (current[key] === undefined) return;
  const next = { ...current };
  delete next[key];
  pendingAgents.set(next);
}

export function clearPendingAgentsOf(kind: AgentKind): void {
  const prefix = `${kind}:`;
  const current = pendingAgents();
  const next = Object.fromEntries(Object.entries(current).filter(([key]) => !key.startsWith(prefix)));
  if (Object.keys(next).length !== Object.keys(current).length) pendingAgents.set(next);
}

function reconcilePendingAgents(): void {
  if (Object.keys(pendingAgents()).length > 0) pendingAgents.set({});
}

const STUDIO_PANEL_SECTION: Record<string, StudioSection> = {
  prompt: "create",
  uikit: "media",
  explore: "examples",
};

const MONITOR_PANEL_ALIASES: Record<string, string> = {
  log: "task-log",
  logs: "task-log",
};

let panelOpener: ((id: string) => void) | null = null;

/** Registers the dock's `openPanel` callback without creating a top-level circular import with `panels.ts`. */
export function registerPanelOpener(opener: (id: string) => void): void {
  panelOpener = opener;
}

export function isFullWidthScreen(): boolean {
  return false;
}

export function go(next: Screen): void {
  const target: Screen = next === "explore" ? "studio" : next;
  if (screen() !== target) closeForm();
  if (next === "explore") studioSection.set("examples");
  screen.set(target);
}

export function openStudio(nextSection?: StudioSection): void {
  if (nextSection !== undefined) studioSection.set(nextSection);
  go("studio");
}

/**
 * Routes non-dock Studio section aliases to Studio, and opens dock panels
 * (`builder`, `work`, `terminal`, `task-plan`, `usage`, `system`, `task-log`,
 * `generate`, `viewer`, `browser`, `notes`, `plugin:*`) directly in the right dock
 * without navigating away from the active screen.
 */
export function openProjectPanel(id: string): void {
  if (id === "uikit") {
    viewerUiKitMode.set(true);
    openStudio("media");
    return;
  }
  const studioTarget = STUDIO_PANEL_SECTION[id];
  if (studioTarget !== undefined) {
    openStudio(studioTarget);
    return;
  }
  panelOpener?.(MONITOR_PANEL_ALIASES[id] ?? id);
}

export function selectProject(id: string): void {
  if (selectedProjectId() !== id) {
    closeForm();
    selectedProjectId.set(id);
    selectedTaskId.set(null);
  }
}

export function selectTask(id: string | null): void {
  if (selectedTaskId() !== id) closeForm();
  selectedTaskId.set(id);
}

/** Opens one task's chat. The row press still only selects; this is the separate Open action. */
export function openTaskView(id: string): void {
  const task = snapshot().tasks.find((row) => row.id === id);
  if (task === undefined) return;
  closeForm();
  if (selectedProjectId() !== task.projectId) selectedProjectId.set(task.projectId);
  selectedTaskId.set(id);
  screen.set("task");
  if (!taskTabs().includes(id)) taskTabs.set([...taskTabs(), id]);
  try {
    host.post("ada.task.open", { taskId: id });
  } catch {
    // The header still shows the task. Messages arrive with the next snapshot.
  }
}

/** Removes a tab without deciding what the screen shows (a task that was deleted). */
export function removeTaskTab(id: string): void {
  if (!taskTabs().includes(id)) return;
  taskTabs.set(taskTabs().filter((tab) => tab !== id));
}

/**
 * Closes a tab (its cross, or the task leaving the database): the previous tab takes the screen,
 * else the first; with none left the create wizard opens, as the legacy `closeTaskTab` did.
 */
export function closeTaskTab(id: string): void {
  const tabs = taskTabs();
  const at = tabs.indexOf(id);
  if (at < 0) return;
  const next = tabs.filter((tab) => tab !== id);
  taskTabs.set(next);
  if (screen() !== "task" || selectedTaskId() !== id) return;
  const target = next[Math.max(0, at - 1)] ?? next[0];
  if (target !== undefined) openTaskView(target);
  else {
    go("projects");
    openProjectCreate();
  }
}

/** Ctrl+Tab and Ctrl+Shift+Tab: the next or previous open task, wrapping around. */
export function cycleTaskTab(step: number): void {
  const tabs = taskTabs();
  if (tabs.length === 0) return;
  const at = screen() === "task" ? tabs.indexOf(selectedTaskId() ?? "") : -1;
  const index = at < 0 ? (step > 0 ? 0 : tabs.length - 1) : (at + step + tabs.length) % tabs.length;
  openTaskView(tabs[index]);
}

/** Leaves the chat on screen and goes back to the project's task table. */
export function leaveTask(): void {
  if (screen() === "task") go("tasks");
}

export function cycleLang(): void {
  setLanguage(LANG_ORDER[(LANG_ORDER.indexOf(lang()) + 1) % LANG_ORDER.length]);
}

/** Shows the language now and saves it as the interface language setting. */
export function setLanguage(next: Lang): void {
  lang.set(next);
  if (snapshot().settings.language !== next) saveSettings({ language: next });
}

/** Moves the selection of the active screen's list by `step` rows (keyboard navigation). */
export function moveSelection(step: number): void {
  const pick = <T extends { id: string }>(rows: readonly T[], current: string | null): string | null => {
    if (rows.length === 0) return null;
    const at = rows.findIndex((r) => r.id === current);
    const next = at < 0 ? (step > 0 ? 0 : rows.length - 1) : Math.min(rows.length - 1, Math.max(0, at + step));
    return rows[next].id;
  };
  switch (screen()) {
    case "explore":
    case "studio":
      // Only inside the open detail: the next or previous piece of the gallery.
      if (selectedAssetId() !== null) selectedAssetId.set(pick(visibleAssets(), selectedAssetId()));
      break;
    case "projects": {
      const id = pick(snapshot().projects, selectedProjectId());
      if (id !== null) selectProject(id);
      break;
    }
    case "tasks":
      selectTask(pick(projectTasks(), selectedTaskId()));
      break;
    case "settings": {
      if (inModels()) {
        const id = pick(orderedProviderRows(), providerId());
        if (id !== null) selectProvider(id);
      } else {
        moveSection(step);
      }
      break;
    }
    default:
  }
}

/** Opens the selected project's tasks (the same as pressing its card). */
export function openSelected(): void {
  if (screen() === "projects" && selectedProjectId() !== null) go("tasks");
}

/** Alt+N: the New form of the active screen (a project, or a task in the selected project). */
export function newForSelected(): void {
  if (screen() === "projects") openProjectCreate();
  else if (screen() === "tasks" && selectedProjectId() !== null) openTaskCreate(selectedProjectId()!);
}

/** Alt+E: the Edit form of the selected project or task. */
export function editSelected(): void {
  if (screen() === "projects" && selectedProjectId() !== null) openProjectEdit(selectedProjectId()!);
  else if (screen() === "tasks" && selectedTaskId() !== null) openTaskEdit(selectedTaskId()!);
}

type BuilderRejection = NonNullable<import("./types").BuilderRunState["error"]>;
const builderRejections = new Map<string, BuilderRejection>();

function isBuilderRejection(error: unknown): error is BuilderRejection {
  if (typeof error === "string") return error.trim() !== "";
  if (error === null || typeof error !== "object") return false;
  const record = error as { code?: unknown; message?: unknown };
  return record.code === "rejected" || (record.code === undefined && typeof record.message === "string" && record.message.trim() !== "");
}

function builderRejectionOfState(state: { error?: unknown } | null | undefined): BuilderRejection | null {
  if (state === null || state === undefined) return null;
  return isBuilderRejection(state.error) ? state.error : null;
}

/** Removes the Builder rejection kept for `projectId` (or every project) from the state and screen. */
export function clearBuilderRejection(projectId?: string): void {
  if (projectId === undefined) {
    builderRejections.clear();
    return;
  }
  builderRejections.delete(projectId);
  const current = snapshot().builder?.run?.[projectId];
  if (current === undefined || current.error === undefined) return;
  const next = { ...current };
  delete next.error;
  snapshot.set({
    ...snapshot(),
    builder: { ...snapshot().builder, run: { ...snapshot().builder?.run, [projectId]: next } },
  });
}

function withBuilderRejections(snap: Snapshot): Snapshot {
  const run = { ...(snap.builder?.run ?? {}) };
  for (const [id, state] of Object.entries(run)) {
    if (state.run !== null && state.run !== undefined) {
      builderRejections.delete(id);
      continue;
    }
    const rejection = builderRejectionOfState(state);
    if (rejection !== null) builderRejections.set(id, rejection);
  }
  if (builderRejections.size === 0) return snap;
  for (const [id, rejection] of builderRejections) {
    const current = run[id];
    if (current?.run !== null && current?.run !== undefined) continue;
    run[id] = { ...(current ?? { projectId: id, run: null }), error: rejection };
  }
  return { ...snap, builder: { ...(snap.builder ?? {}), run } };
}

/** Applies a refreshed snapshot, keeping selections that still exist. */
function applySnapshot(next: Snapshot): void {
  const previousLanguage = snapshot().settings.language;
  const rawIntegrations = (next as { integrations?: unknown }).integrations;
  const normalized = snapshotIntegrationStatuses(rawIntegrations);
  const merged = withBuilderRejections(next);
  snapshot.set(shareJson(snapshot(), normalized === undefined ? merged : { ...merged, integrations: normalized }));
  reconcilePendingAgents();
  // A language saved from Settings (or from the shell) changes the interface language at once;
  // a refresh that leaves the setting alone keeps a language chosen with Alt+L.
  if (next.settings.language !== previousLanguage && isLang(next.locale)) lang.set(next.locale);
  if (!next.projects.some((p) => p.id === selectedProjectId())) {
    selectedProjectId.set(next.projects[0]?.id ?? null);
    selectedTaskId.set(null);
  }
  if (!next.assets.some((a) => a.id === selectedAssetId())) selectedAssetId.set(null);
  // Keep an explicit provider selection while the row still exists (availability may change while
  // an endpoint/key is being configured); clear only when the provider leaves the snapshot.
  const draftProvider = next.providers.find((provider) => provider.id === providerId());
  if (providerId() !== "" && draftProvider === undefined) {
    providerId.set("");
    modelDraft.set("");
    keyDraft.set("");
    providerError.set(null);
  } else if (
    modelDraft() !== "" &&
    (draftProvider === undefined || !pairModelValid(providerId(), modelDraft()) || !modelOffered(draftProvider, modelDraft()))
  ) {
    modelDraft.set("");
  }
  if (selectedTaskId() !== null && !next.tasks.some((task) => task.id === selectedTaskId())) {
    selectedTaskId.set(null);
  }
  // One task at a time: when the one on screen is gone, the view returns to the table.
  if (screen() === "task") {
    const current = selectedTaskId();
    const alive = current !== null && next.tasks.some((task) => task.id === current);
    if (!alive) {
      selectedTaskId.set(null);
      screen.set("tasks");
    }
  }
  // An open edit form whose record is gone has nothing left to save.
  const open = form();
  if (open?.mode === "edit") {
    const exists =
      open.kind === "project"
        ? next.projects.some((p) => p.id === open.id)
        : next.tasks.some((task) => task.id === open.id);
    if (!exists) closeForm();
  }
}

export interface ShortcutHandlers {
  toggleSidebar?: () => void;
  toggleDock?: () => void;
  focusSearch?: () => void;
  focusNewTask?: () => void;
  stopTurn?: () => void;
  openModelPicker?: () => void;
}

let shortcutHandlers: ShortcutHandlers = {};

export function registerShortcutHandlers(handlers: ShortcutHandlers): void {
  shortcutHandlers = { ...shortcutHandlers, ...handlers };
}

/** Wires the shell channel (`nsh/host`): events in, posts out. Call once from the root. */
export function connectHost(): void {
  // The shell's rail sends `ada.navigate`; a refresh sends a fresh `ada.snapshot`.
  host.on<{ screen?: unknown }>("ada.navigate", (data) => {
    if (isScreen(data?.screen)) go(data.screen);
  });
  // A system-tray entry (`ada.tray.action`, the legacy `tray:action`): the shell brings the
  // window forward and navigates on its own, and only `new` adds something no navigation
  // carries — the create wizard, the same as the header's New project button. Any other value
  // (`settings`, which arrives as its own navigation) is left to the shell.
  host.on<{ action?: unknown }>("ada.tray.action", (data) => {
    if (data?.action !== "new") return;
    go("projects");
    openProjectCreate();
  });
  host.on<Snapshot>("ada.snapshot", (data) => applySnapshot(data));
  host.on<Mutation>("ada.mutation", (data) => onMutation(data));
  // The decorations the compositor granted (`ada.window.chrome`, L1-host), once before the first
  // frame and again after a restart: `server` means the system draws the title bar, so the views
  // hide theirs. No event (an old host, a test) keeps the bar as it was.
  host.on<{ decorations?: unknown }>("ada.window.chrome", (data) =>
    windowDecorations.set(data?.decorations === "server" ? "server" : data?.decorations === "client" ? "client" : null),
  );
  host.on<NonNullable<Snapshot["builder"]>["backend"]>("builder.backend", (backend) => {
    snapshot.set({ ...snapshot(), builder: { ...snapshot().builder, backend: backend ?? null } });
  });
  host.on<import("./types").BuilderRunState | null>("builder.run", (state) => {
    if (state === null || typeof state !== "object") return;
    const id = state.projectId ?? state.run?.projectId;
    if (!id) return;
    const rejection = builderRejectionOfState(state);
    if (state.run !== null && state.run !== undefined) builderRejections.delete(id);
    else if (rejection !== null) builderRejections.set(id, rejection);
    else if (state.error === null) builderRejections.delete(id);
    snapshot.set({ ...snapshot(), builder: { ...snapshot().builder, run: { ...snapshot().builder?.run, [id]: rejection !== null ? { ...state, error: rejection } : state } } });
  });
  host.on<{ projectId?: unknown; runs?: unknown } | null>("builder.runs", (data) => {
    if (data === null || typeof data !== "object" || typeof data.projectId !== "string" || !Array.isArray(data.runs)) return;
    const runs = data.runs.filter((run): run is import("./types").BuilderRun => run !== null && typeof run === "object");
    snapshot.set({ ...snapshot(), builder: { ...snapshot().builder, runs: [...(snapshot().builder?.runs ?? []).filter((run) => run.projectId !== data.projectId), ...runs] } });
  });
  host.on<unknown>("integrations.status", applyIntegrationStatus);
  host.on<unknown>("integrations.action", applyIntegrationAction);
  host.on<unknown>("quality.metrics", applyQualityReply);
  // Keyboard navigation inside the views (they need the keyboard focus, which the shell gives
  // them when it navigates).
  keymap.bind(
    {
      "alt+down": () => moveSelection(1),
      "alt+up": () => moveSelection(-1),
      "alt+enter": openSelected,
      "alt+l": cycleLang,
      "alt+n": newForSelected,
      "alt+e": editSelected,
      "alt+s": () => (screen() === "settings" ? (inModels() ? saveDefault() : undefined) : submitForm()),
      "alt+k": () => (inModels() ? focusField("key") : undefined),
      "alt+m": () => (inModels() ? focusField("model") : undefined),
      "alt+x": () => (inModels() ? clearKey() : undefined),
      "alt+o": () => {
        const id = selectedTaskId();
        if (id !== null && (screen() === "tasks" || screen() === "projects")) openTaskView(id);
      },
      "alt+left": () => {
        if (inModels()) cycleModel(-1);
        else if (screen() === "task") leaveTask();
      },
      "alt+right": () => (inModels() ? cycleModel(1) : undefined),
      // Alt+PageUp / Alt+PageDown always move between the Settings sections (Alt+Up/Down pick a
      // provider while Models is open).
      "alt+pageup": () => moveSection(-1),
      "alt+pagedown": () => moveSection(1),
      "alt+t": () => cycleAppearance("theme", snapshot().settingsChoices.themes.map((theme) => theme.id)),
      "alt+d": () => cycleAppearance("density", snapshot().settingsChoices.densities),
      "alt+f": () => cycleAppearance("uiFontSize", snapshot().settingsChoices.uiFontSizes),
      "alt+p": () => toggleTaskFlag("pinned"),
      "alt+w": () => toggleTaskFlag("inWork"),
      "alt+a": () => toggleTaskFlag("archived"),
      // The legacy Ctrl+Tab: the next open task, even from another screen.
      "mod+tab": () => cycleTaskTab(1),
      "mod+shift+tab": () => cycleTaskTab(-1),
      "mod+b": () => shortcutHandlers.toggleSidebar?.(),
      "mod+shift+b": () => shortcutHandlers.toggleDock?.(),
      "mod+n": () => {
        go("projects");
        openProjectCreate();
      },
      "mod+,": () => go("settings"),
      "mod+k": () => shortcutHandlers.focusSearch?.(),
      "mod+shift+n": () => {
        const pid =
          selectedProjectId() ??
          (screen() === "task"
            ? (snapshot().tasks.find((task) => task.id === selectedTaskId())?.projectId ?? null)
            : null);
        if (pid === null) return;
        selectProject(pid);
        if (screen() === "tasks") {
          openTaskCreate(pid);
        } else {
          go("projects");
          shortcutHandlers.focusNewTask?.();
        }
      },
      "mod+shift+s": () => shortcutHandlers.stopTurn?.(),
      "mod+shift+m": () => {
        if (screen() === "task") shortcutHandlers.openModelPicker?.();
      },
      escape: () => (renamingTask() !== null ? renamingTask.set(null) : selectedAssetId() !== null ? closeAsset() : closeForm()),
    },
    { when: "always" },
  );
  // Live appearance: the shell publishes the NSH theme generated from the saved settings
  // (`theme.rs` `nsh_theme_json`) and whether it is dark. `setTheme` applies colours, `--radius`
  // and `font-mono` at once (radius and monoFont live); `setColorScheme` follows the palette's
  // light/dark mode. Both throw only if the value is invalid; a host without them keeps its look.
  effect(() => {
    const theme = snapshot().theme;
    if (theme) {
      try {
        setTheme({
          ...theme,
          cssVars: {
            ...theme.cssVars,
            theme: { ...(theme.cssVars.theme ?? {}), "font-sans": uiStack(), "font-mono": terminalStack() },
          },
        });
      } catch {
        // A theme value NSH cannot read leaves the shown theme untouched.
      }
    }
    const dark = snapshot().themeDark;
    if (typeof dark === "boolean") {
      try {
        setColorScheme(dark ? "dark" : "light");
      } catch {
        // Off the theming hosts the appearance stays as configured.
      }
    }
  });
  // Always-visible scrollbars are the views' own: the shell cannot reach them.
  effect(() => {
    try {
      Scrollbar.setTheme(
        settingBool("alwaysShowScrollbars")
          ? {
              mode: "always",
              vertical: {
                class: "absolute inset-y-0 end-0 w-3 p-0.5",
                thumbClass: "w-full rounded-full bg-foreground/30 hover:bg-foreground/50",
              },
            }
          : null,
      );
    } catch {
      // A host without the scrollbar theme keeps the platform's indicator.
    }
  });
  // Active screen, locale and counts go back to the shell for its rail and status bar.
  effect(() => {
    const report: StateReport = {
      screen: screen(),
      lang: lang(),
      projectName: selectedProject()?.name ?? null,
      taskTitle:
        (screen() === "task"
          ? snapshot().tasks.find((task) => task.id === selectedTaskId())?.title
          : selectedTask()?.title) ?? null,
      visibleAssets: visibleAssets().length,
      totalAssets: snapshot().assets.length,
      // Null does not clear the shell's memory. Leaving the screen keeps the last transcript
      // available for the next refresh; opening a task sends its id.
      openTaskId: screen() === "task" ? selectedTaskId() : null,
    };
    try {
      host.post("ada.state", report);
    } catch {
      // No host or not granted: the screen still works on its own.
    }
  });
  if (screen() === "task" && selectedTaskId() !== null) {
    try {
      host.post("ada.task.open", { taskId: selectedTaskId() });
    } catch {
      // A deep link still renders the task row from the snapshot it already has.
    }
  }
}

export function requestRefresh(): void {
  host.post("ada.refresh", null);
}

// ---- Project order and identity ---------------------------------------------------------------
//
// Both writes are optimistic: the sidebar and the project header follow the new order, glyph,
// emoji or tint at once, and the host's snapshot confirms it. A refusal restores the previous
// values, asks for a fresh snapshot and says why.

export const PROJECT_REORDER = "ada.project.reorder";
export const PROJECT_IDENTITY = "ada.project.identity";
let projectOrderBackup: Project[] | null = null;
let projectIdentityBackup: { id: string; icon?: string; color?: string } | null = null;

function placeProject(patch: Partial<Project> & { id: string }): void {
  snapshot.set({
    ...snapshot(),
    projects: snapshot().projects.map((project) => (project.id === patch.id ? { ...project, ...patch } : project)),
  });
}

/** Puts the projects in the order of `ids` (which must name every project once) and posts it. */
export function reorderProjects(ids: readonly string[]): boolean {
  const current = snapshot().projects;
  if (ids.length !== current.length) return false;
  const byId = new Map(current.map((project) => [project.id, project]));
  const seen = new Set<string>();
  const ordered: Project[] = [];
  for (const id of ids) {
    const project = byId.get(id);
    if (project === undefined || seen.has(id)) return false;
    seen.add(id);
    ordered.push(project);
  }
  if (ordered.length !== current.length) return false;
  projectOrderBackup = current;
  snapshot.set({ ...snapshot(), projects: ordered });
  try {
    host.post(PROJECT_REORDER, { ids: [...ids] });
  } catch {
    projectOrderBackup = null;
    snapshot.set({ ...snapshot(), projects: current });
    notice.set({ text: t("work.error") });
    return false;
  }
  return true;
}

/** Shows the identity at once and saves it through `ada.project.identity`. */
export function setProjectIdentity(id: string, icon: string, color: string): void {
  const target = snapshot().projects.find((project) => project.id === id);
  if (target === undefined) return;
  projectIdentityBackup = { id, icon: target.icon, color: target.color };
  placeProject({ id, icon, color });
  try {
    host.post(PROJECT_IDENTITY, { id, icon, color });
  } catch {
    const backup = projectIdentityBackup;
    projectIdentityBackup = null;
    if (backup !== null) placeProject({ id: backup.id, icon: backup.icon ?? "", color: backup.color ?? "" });
    notice.set({ text: t("work.error") });
  }
}

/** Answers the two project writes: keep the optimistic state on success, roll back and refresh on error. */
function onProjectWrite(result: Mutation): boolean {
  if (result.action === PROJECT_REORDER) {
    if (!result.ok) {
      const backup = projectOrderBackup;
      projectOrderBackup = null;
      if (backup !== null) snapshot.set({ ...snapshot(), projects: backup });
      notice.set({ text: result.error });
      requestRefresh();
    } else {
      projectOrderBackup = null;
    }
    return true;
  }
  if (result.action === PROJECT_IDENTITY) {
    if (!result.ok) {
      const backup = projectIdentityBackup;
      projectIdentityBackup = null;
      if (backup !== null) placeProject({ id: backup.id, icon: backup.icon ?? "", color: backup.color ?? "" });
      notice.set({ text: result.error });
      requestRefresh();
    } else {
      projectIdentityBackup = null;
      notice.set({ text: `${t("noticeProjectSaved")}: ${result.label}` });
    }
    return true;
  }
  return false;
}

// ---- Integrations: per-integration checks -----------------------------------------------------
//
// `integrations.check {id}` runs one probe in the shell, off the paint thread. The answer is the
// `integrations.status` event (one flat result with its `id`) or a snapshot whose
// `integrations.status` map carries it; an id the map lacks has not been checked yet. A button stays
// in "checking" until its id is answered; the timeout window frees it if the shell never does.

const INTEGRATION_STATES = ["ok", "failed", "missing", "unavailable"];
/** The shell's probe timeout is 8 s; past this window the button frees itself. */
const INTEGRATION_WINDOW_MS = 15_000;
/** The ids being checked now. */
export const integrationChecking = signal<string[]>([]);
/** `checkedAt` each pending id had when its check started: a snapshot answers by changing it. */
const integrationBase = new Map<string, number | undefined>();
const integrationTimers = new Map<string, ReturnType<typeof setTimeout>>();

export const integrationStatus = (id: string): IntegrationStatus | undefined => snapshot().integrations?.status?.[id];

/** REA is ready when any coherent source says so: detection ok, verified tooling, or an ok check. */
export function reaReadyFrom(detectionOk: boolean, toolingReady: boolean, integrationOk: boolean): boolean {
  return detectionOk || toolingReady || integrationOk;
}

/** A ready REA source suppresses stale non-ok check details (for example an old not-installed). */
export function reaDetailFrom(
  detail: string | null | undefined,
  state: IntegrationStatus["state"] | "unchecked",
  ready: boolean,
): string {
  const text = typeof detail === "string" ? detail.trim() : "";
  if (text === "" || (ready && state !== "ok")) return "";
  return text;
}

/** Accepts the snapshot's `integrations.status` map and a flat `integrations.rea` map alike. */
function snapshotIntegrationStatuses(value: unknown): Snapshot["integrations"] | undefined {
  if (!isObjectRecord(value)) return undefined;
  const nested = isObjectRecord(value.status) ? value.status : undefined;
  const sources = nested === undefined ? [value] : [nested, value];
  const status: Record<string, IntegrationStatus> = {};
  for (const source of sources) {
    for (const [id, entry] of Object.entries(source)) {
      if (id === "status" || status[id] !== undefined) continue;
      if (!isObjectRecord(entry) || typeof entry.state !== "string" || !INTEGRATION_STATES.includes(entry.state)) continue;
      status[id] = entry as unknown as IntegrationStatus;
    }
  }
  return { status };
}

function integrationIdle(id: string): void {
  const timer = integrationTimers.get(id);
  if (timer !== undefined) clearTimeout(timer);
  integrationTimers.delete(id);
  integrationBase.delete(id);
  if (integrationChecking().includes(id)) integrationChecking.set(integrationChecking().filter((other) => other !== id));
}

export function checkIntegration(id: string): void {
  if (integrationChecking().includes(id)) return;
  integrationBase.set(id, integrationStatus(id)?.checkedAt);
  integrationChecking.set([...integrationChecking(), id]);
  try {
    host.post("integrations.check", { id });
  } catch {
    integrationIdle(id);
    return;
  }
  integrationTimers.set(id, setTimeout(() => integrationIdle(id), INTEGRATION_WINDOW_MS));
}

/** The ids the first opening of Integrations checks on its own. */
const AUTO_CHECKED = ["searxng", "context7", "ida-pro", "rea"];
let integrationsOpened = false;

/** Like the legacy panel loading its status on open: the first mount of Integrations in this session checks once; Test repeats on demand. */
export function checkIntegrationsOnOpen(): void {
  if (integrationsOpened) return;
  integrationsOpened = true;
  untracked(() => AUTO_CHECKED.forEach(checkIntegration));
}

/** The `integrations.status` event: one flat result `{ id, state, detail?, code?, latencyMs?, checkedAt?, version?, checks?, actions? }`. Anything else is ignored. */
function applyIntegrationStatus(data: unknown): void {
  const { id, ...entry } = (data ?? {}) as { id?: unknown } & Partial<IntegrationStatus>;
  if (typeof id !== "string" || id === "" || typeof entry.state !== "string" || !INTEGRATION_STATES.includes(entry.state)) return;
  snapshot.set({ ...snapshot(), integrations: { status: { ...snapshot().integrations?.status, [id]: entry as IntegrationStatus } } });
  integrationIdle(id);
}

const INTEGRATION_ACTION_WINDOW_MS = 180_000;
export const integrationActionBusy = signal<Record<string, string | null>>({});
export const integrationActionResult = signal<Record<string, IntegrationActionResult | undefined>>({});
const integrationActionTimers = new Map<string, ReturnType<typeof setTimeout>>();

function integrationActionIdle(id: string): void {
  const timer = integrationActionTimers.get(id);
  if (timer !== undefined) clearTimeout(timer);
  integrationActionTimers.delete(id);
  if (integrationActionBusy()[id] != null) {
    const next = { ...integrationActionBusy() };
    delete next[id];
    integrationActionBusy.set(next);
  }
}

export function runIntegrationAction(id: string, action: string): void {
  if (id === "" || action === "" || integrationActionBusy()[id] != null) return;
  const requestId = `${id}:${action}:${Date.now()}`;
  integrationActionBusy.set({ ...integrationActionBusy(), [id]: action });
  const cleared = { ...integrationActionResult() };
  delete cleared[id];
  integrationActionResult.set(cleared);
  try {
    host.post("integrations.action", { requestId, id, action });
  } catch {
    integrationActionIdle(id);
    integrationActionResult.set({
      ...integrationActionResult(),
      [id]: { requestId, id, action, ok: false, error: t("work.error") },
    });
    return;
  }
  integrationActionTimers.set(id, setTimeout(() => integrationActionIdle(id), INTEGRATION_ACTION_WINDOW_MS));
}

function applyIntegrationAction(data: unknown): void {
  if (typeof data !== "object" || data === null) return;
  const row = data as Record<string, unknown>;
  const id = typeof row.id === "string" ? row.id : "";
  const action = typeof row.action === "string" ? row.action : "";
  if (id === "" || action === "" || typeof row.ok !== "boolean") return;
  const result: IntegrationActionResult = {
    ...(typeof row.requestId === "string" ? { requestId: row.requestId } : {}),
    id,
    action,
    ok: row.ok,
    ...(typeof row.detail === "string" ? { detail: row.detail } : {}),
    ...(typeof row.error === "string" ? { error: row.error } : {}),
  };
  integrationActionIdle(id);
  integrationActionResult.set({ ...integrationActionResult(), [id]: result });
  if (result.ok) {
    const checkId = id === "research" ? "searxng" : id;
    checkIntegration(checkId);
  }
}

/**
 * Reasoning effort levels reported by `ada.provider.models` for one provider, keyed by model id.
 * A successful response replaces the provider's map; an error clears it so a stale detected list
 * never outlives the request that produced it.
 */
export const providerModelsEffortsMap = signal<Record<string, Record<string, string[]>>>({});

/**
 * The reasoning effort levels for `(providerId, modelId)`: a live refresh's non-empty list wins;
 * when a refresh does not declare this model's levels (or declares none), the snapshot's declared
 * metadata is kept instead of emptying the list under an open picker. `null` means nothing
 * declared that model; no hardcoded or provider-wide fallback exists.
 */
export function modelEffortsEntry(
  providerId: string | undefined,
  modelId: string | undefined,
): string[] | null {
  const provider = providerId ?? "";
  const model = modelId ?? "";
  if (provider === "" || model === "") return null;
  const detectedMap = providerModelsEffortsMap()[provider];
  const detected = detectedMap?.[model];
  if (Array.isArray(detected) && detected.length > 0) return [...detected];
  const specific = snapshot().modelEfforts?.[provider]?.[model];
  if (Array.isArray(specific)) return [...specific];
  if (specific !== null && typeof specific === "object") {
    if (specific.effortSupported === false) return [];
    return Array.isArray(specific.efforts) ? [...specific.efforts] : [];
  }
  return detectedMap !== undefined ? [] : null;
}

/** Valid reasoning effort levels for `(providerId, modelId)`, only from the snapshot's model metadata. */
export function modelEffortsFor(
  providerId: string | undefined,
  modelId: string | undefined,
): string[] {
  return modelEffortsEntry(providerId, modelId) ?? [];
}

/**
 * Live metadata reported by `ada.provider.models` for one provider: free flags, declared
 * capabilities and context windows, keyed by model id. Absent maps (an older shell) stay empty and
 * every helper falls back to the snapshot.
 */
export const providerModelsFreeMap = signal<Record<string, Record<string, boolean>>>({});
export const providerModelsCapsMap = signal<Record<string, Record<string, ModelCaps>>>({});
export const providerModelsContextsMap = signal<Record<string, Record<string, number>>>({});
export const providerModelsMaxOutputsMap = signal<Record<string, Record<string, number>>>({});

/** Current context window for `(providerId, modelId)`, or `null` when unknown. */
export function modelContextFor(
  providerId: string | undefined,
  modelId: string | undefined,
): number | null {
  const provider = providerId ?? "";
  const model = modelId ?? "";
  if (provider === "" || model === "") return null;
  const live = providerModelsContextsMap()[provider]?.[model];
  if (typeof live === "number" && Number.isFinite(live) && live > 0) return live;
  const raw = snapshot().modelContexts?.[provider]?.[model];
  if (typeof raw === "number") return Number.isFinite(raw) && raw > 0 ? raw : null;
  if (raw !== null && typeof raw === "object") {
    const value = raw.contextTokens ?? raw.tokens;
    return typeof value === "number" && Number.isFinite(value) && value > 0 ? value : null;
  }
  return null;
}

/** Declared max output tokens for `(providerId, modelId)`: live refresh first, then the snapshot of the same pair. */
export function modelMaxOutputFor(
  providerId: string | undefined,
  modelId: string | undefined,
): number | null {
  const provider = providerId ?? "";
  const model = modelId ?? "";
  if (provider === "" || model === "") return null;
  const live = providerModelsMaxOutputsMap()[provider]?.[model];
  if (typeof live === "number" && Number.isFinite(live) && live > 0) return live;
  const raw = snapshot().modelMaxOutputs?.[provider]?.[model];
  if (typeof raw === "number") return Number.isFinite(raw) && raw > 0 ? raw : null;
  if (raw !== null && typeof raw === "object") {
    const value = raw.maxOutputTokens ?? raw.tokens;
    return typeof value === "number" && Number.isFinite(value) && value > 0 ? value : null;
  }
  return null;
}

/**
 * Whether a model is free: only the provider catalog metadata (live refresh map or snapshot
 * `modelFree`). A missing flag means not free; the model id is never inspected.
 */
export function modelFree(providerId: string | undefined, modelId: string | undefined): boolean {
  const provider = providerId ?? "";
  const model = modelId ?? "";
  if (provider === "" || model === "") return false;
  const live = providerModelsFreeMap()[provider]?.[model];
  const value = typeof live === "boolean" ? live : snapshot().modelFree?.[provider]?.[model];
  return value === true;
}

/** Declared capabilities of a model, from the refresh map or the snapshot; empty when undeclared. */
export function modelCaps(providerId: string | undefined, modelId: string | undefined): ModelCaps {
  const provider = providerId ?? "";
  const model = modelId ?? "";
  if (provider === "" || model === "") return {};
  const live = providerModelsCapsMap()[provider]?.[model];
  const raw = live ?? snapshot().modelCaps?.[provider]?.[model];
  if (raw === null || typeof raw !== "object") return {};
  const out: ModelCaps = {};
  if (typeof raw.tools === "boolean") out.tools = raw.tools;
  if (typeof raw.reasoning === "boolean") out.reasoning = raw.reasoning;
  if (typeof raw.vision === "boolean") out.vision = raw.vision;
  return out;
}

// A snapshot answers a pending check when that id's `checkedAt` moved.
effect(() => {
  const map = snapshot().integrations?.status;
  for (const id of integrationChecking()) {
    const at = map?.[id]?.checkedAt;
    if (at !== undefined && at !== integrationBase.get(id)) integrationIdle(id);
  }
});

// ---- Quality metrics: `snapshot.quality` and the `quality.metrics` query -----------------------
//
// The snapshot already carries the summary; the panel's Refresh posts `quality.metrics` and the
// shell answers with the same event name. A rejected query answers `{ schema, error: { code,
// message } }`, shown as the panel's readable error. Nothing is invented when the reply is absent
// or malformed.

export const qualityBusy = signal(false);
export const qualityError = signal<string | null>(null);
const QUALITY_WINDOW_MS = 15_000;
let qualityTimer: ReturnType<typeof setTimeout> | undefined;

function clearQualityTimer(): void {
  if (qualityTimer !== undefined) {
    clearTimeout(qualityTimer);
    qualityTimer = undefined;
  }
}

function isObjectRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function isQualitySummary(value: Record<string, unknown>): boolean {
  return typeof value.schema === "number" && isObjectRecord(value.totals) && Array.isArray(value.runs);
}

function applyQualityReply(data: unknown): void {
  clearQualityTimer();
  qualityBusy.set(false);
  if (!isObjectRecord(data)) {
    qualityError.set(t("work.error"));
    return;
  }
  if (data.error !== undefined && data.error !== null) {
    const error = data.error;
    const message = isObjectRecord(error) && typeof error.message === "string" ? error.message.trim() : "";
    qualityError.set(message !== "" ? message : t("work.error"));
    return;
  }
  if (!isQualitySummary(data)) {
    qualityError.set(t("work.error"));
    return;
  }
  qualityError.set(null);
  snapshot.set({ ...snapshot(), quality: data as unknown as QualitySummary });
}

/** Posts `quality.metrics` (all runs, or one project) and resolves through `applyQualityReply`. */
export function refreshQuality(projectId?: string): void {
  if (qualityBusy()) return;
  qualityError.set(null);
  qualityBusy.set(true);
  const project = projectId?.trim() ?? "";
  try {
    host.post("quality.metrics", project === "" ? {} : { projectId: project });
  } catch {
    qualityBusy.set(false);
    qualityError.set(t("work.error"));
    return;
  }
  clearQualityTimer();
  qualityTimer = setTimeout(() => {
    qualityTimer = undefined;
    if (qualityBusy()) {
      qualityBusy.set(false);
      qualityError.set(t("work.error"));
    }
  }, QUALITY_WINDOW_MS);
}

// ---- Forms: create and edit projects and tasks ------------------------------------------------
//
// The views only collect values. A save posts one of four requests; the shell parses, validates,
// writes through the store and answers with `ada.snapshot` and then `ada.mutation`. Nothing here
// builds SQL or sends a field the shell does not list for that request.

export interface ProjectDraft {
  appKind: AppProjectKind;
  brief: string;
  name: string;
  goal: string;
  targetPath: string;
  targetKind: string;
  folder?: string;
  provider: string;
  model: string;
  orchestratorEffort?: string;
  orchestratorChain?: ChainTarget[];
  orchestratorRotate?: boolean;
  specialistRuntime: string;
  specialistModel: string;
  specialistEffort: string;
  specialistRotate: boolean;
  localModel: string;
  starterRequest: string;
  privateUseAcknowledged: boolean;
}

export interface TaskDraft {
  title: string;
  request: string;
  provider: string;
  model: string;
  permissionMode: string;
  inWork: boolean;
  pinned: boolean;
  archived: boolean;
}

export type Form =
  | { kind: "project"; mode: "create" }
  | { kind: "project"; mode: "edit"; id: string }
  | { kind: "task"; mode: "create"; projectId: string }
  | { kind: "task"; mode: "edit"; id: string };

/** An error from the shell: readable text, and the draft key it belongs to when it has one. */
export interface FormError {
  message: string;
  field: string | null;
}

export interface Notice {
  text: string;
}

export const form = signal<Form | null>(null);
export const formError = signal<FormError | null>(null);
export const saving = signal(false);
export const notice = signal<Notice | null>(null);
/**
 * The project whose composer asked to open the task it creates. Only the project page's Start arms
 * it; the answer to `ada.task.create` consumes it, ok or not, so no later create inherits it. The
 * Tasks form never arms it: it creates, selects and stays.
 */
export const openAfterCreate = signal<string | null>(null);

const first = (list: readonly string[]): string => list[0] ?? "";

/** A stored setting that is a non-empty string, else the fallback (the settings computed is not built yet here). */
function storedText(key: string, fallback: string): string {
  const value = snapshot().settings?.[key];
  return typeof value === "string" && value !== "" ? value : fallback;
}

/** The values of a new project are born from Settings: the saved default provider and model, and the specialist. */
export function blankProject(): ProjectDraft {
  const snap = snapshot();
  const c = snap.choices;
  const rotate = snap.settings?.specialistRotate;
  const orchRotate = snap.settings?.orchestratorRotate;
  const storedSpecialistRuntime = storedText("specialistRuntime", first(c.specialistRuntimes));
  const specialistDefault = storedSpecialistRuntime === "default";
  const provider = snap.selectedProvider !== "" ? snap.selectedProvider : first(c.providers);
  const model = provider !== "" && provider === snap.selectedProvider ? pairForDisplay(provider, snap.selectedModel).model : "";
  return {
    name: "",
    appKind: "web",
    brief: "",
    goal: first(c.goals),
    targetPath: "",
    targetKind: first(c.targetKinds),
    folder: "",
    provider,
    model,
    orchestratorEffort: storedText("orchestratorEffort", "default"),
    orchestratorChain: [],
    orchestratorRotate: typeof orchRotate === "boolean" ? orchRotate : false,
    specialistRuntime: storedSpecialistRuntime,
    specialistModel: specialistDefault ? "" : storedText("specialistModel", ""),
    specialistEffort: specialistDefault ? "default" : storedText("specialistEffort", first(c.specialistEfforts)),
    specialistRotate: typeof rotate === "boolean" ? rotate : true,
    localModel: "",
    starterRequest: "",
    privateUseAcknowledged: false,
  };
}

export function blankTask(): TaskDraft {
  const permissionDefault = snapshot().choices.permissionDefault;
  return {
    title: "",
    request: "",
    provider: "",
    model: "",
    permissionMode: permissionDefault === "auto" ? "auto" : "safety",
    inWork: false,
    pinned: false,
    archived: false,
  };
}

export const projectDraft = signal<ProjectDraft>(blankProject());
export const taskDraft = signal<TaskDraft>(blankTask());

function taskFormProjectId(): string | null {
  const open = form();
  if (open === null || open.kind !== "task") return null;
  if (open.mode === "create") return open.projectId;
  return snapshot().tasks.find((row) => row.id === open.id)?.projectId ?? null;
}

/** The provider a project draft's model belongs to: its own, else the saved selection. */
function projectDraftProvider(draft: ProjectDraft): string {
  const own = draft.provider.trim();
  return own !== "" ? own : snapshot().selectedProvider;
}

export function setProjectField<K extends keyof ProjectDraft>(key: K, value: ProjectDraft[K]): void {
  const current = projectDraft();
  if (key === "provider") {
    const next = value as string;
    if (next !== current.provider) {
      projectDraft.set({ ...current, provider: next, model: "" });
      return;
    }
  }
  if (key === "model") {
    const next = value as string;
    if (next.trim() !== "" && !pairModelValid(projectDraftProvider(current), next)) return;
  }
  projectDraft.set({ ...current, [key]: value });
}

export function setTaskField<K extends keyof TaskDraft>(key: K, value: TaskDraft[K]): void {
  const current = taskDraft();
  if (key === "provider") {
    const next = value as string;
    if (next !== current.provider) {
      taskDraft.set({ ...current, provider: next, model: "" });
      return;
    }
  }
  if (key === "model") {
    const next = value as string;
    const provider = current.provider.trim() !== "" ? current.provider.trim() : inheritedTaskProvider(taskFormProjectId());
    if (next.trim() !== "" && !pairModelValid(provider, next)) return;
  }
  taskDraft.set({ ...current, [key]: value });
}

export function closeForm(): void {
  form.set(null);
  formError.set(null);
  saving.set(false);
}

export function dismissNotice(): void {
  notice.set(null);
}

/** Counts every opening of the create wizard, so its step and its pick start over each time. */
export const createEpoch = signal(0);
export const createMode = signal<"app" | "reverse">("app");

/**
 * The wizard's check before a create is posted: it settles the draft (derived name, trimmed path) and says
 * whether the wizard's own rules let it through. Alt+S and the Create button both go through it.
 */
let createGate: (() => boolean) | null = null;
export function setCreateGate(gate: () => boolean): void {
  createGate = gate;
}

export function openProjectCreate(): void {
  notice.set(null);
  formError.set(null);
  // The wizard starts with no goal chosen: the first one the domain lists is not a decision.
  projectDraft.set({ ...blankProject(), goal: "" });
  createMode.set("app");
  createEpoch.set(createEpoch() + 1);
  form.set({ kind: "project", mode: "create" });
}

export function openProjectEdit(id: string): void {
  const p = snapshot().projects.find((row) => row.id === id);
  if (p === undefined) return;
  notice.set(null);
  formError.set(null);
  const projectSpecialistDefault = p.specialistRuntime === "" || p.specialistRuntime === "default";
  projectDraft.set({
    name: p.name,
    appKind: "web",
    brief: p.brief ?? "",
    goal: p.goal,
    targetPath: p.targetPath,
    targetKind: p.targetKind,
    folder: p.folder,
    provider: p.provider,
    model: pairForDisplay(p.provider, p.model).model,
    orchestratorEffort: p.orchestratorEffort ?? "default",
    orchestratorChain: p.orchestratorTargets ?? [],
    orchestratorRotate: p.orchestratorRotate ?? false,
    specialistRuntime: projectSpecialistDefault ? "default" : p.specialistRuntime,
    specialistModel: projectSpecialistDefault ? "" : p.specialistModel,
    specialistEffort: projectSpecialistDefault ? "default" : p.specialistEffort,
    specialistRotate: p.specialistRotate,
    localModel: p.localModel,
    starterRequest: p.starterRequest,
    privateUseAcknowledged: p.privateUseAcknowledged,
  });
  form.set({ kind: "project", mode: "edit", id });
}

export function openTaskCreate(projectId: string): void {
  openAfterCreate.set(null);
  notice.set(null);
  formError.set(null);
  taskDraft.set(blankTask());
  form.set({ kind: "task", mode: "create", projectId });
}

export function openTaskEdit(id: string): void {
  const task = snapshot().tasks.find((row) => row.id === id);
  if (task === undefined) return;
  notice.set(null);
  formError.set(null);
  const ownProvider = task.ownProvider;
  const modelOwner = ownProvider.trim() !== "" ? ownProvider : inheritedTaskProvider(task.projectId);
  taskDraft.set({
    title: task.title,
    request: task.request,
    provider: ownProvider,
    model: pairForDisplay(modelOwner, task.ownModel).model,
    permissionMode: task.permissionMode === "auto" ? "auto" : "safety",
    inWork: task.inWork,
    pinned: task.pinned,
    archived: task.archived,
  });
  form.set({ kind: "task", mode: "edit", id });
}

/** Alt+P / Alt+W / Alt+A flip a toggle of the open task form (the switches have no keyboard stop). */
export function toggleTaskFlag(key: "pinned" | "inWork" | "archived"): void {
  if (form()?.kind === "task") setTaskField(key, !taskDraft()[key]);
}

/** Posts the open form. The shell answers with `ada.mutation`; until then the form is `saving`. */
export function submitForm(): void {
  const open = form();
  if (open === null || saving()) return;
  if (open.kind === "project" && open.mode === "create" && createGate !== null && !createGate()) return;
  let name: string;
  let body: Record<string, unknown>;
  if (open.kind === "project") {
    const d = projectDraft();
    const shared = {
      name: d.name,
      goal: d.goal,
      provider: d.provider,
      model: d.model,
      ...(d.orchestratorEffort ? { orchestratorEffort: d.orchestratorEffort } : {}),
      ...(d.orchestratorChain && d.orchestratorChain.length > 0 ? { orchestratorChain: d.orchestratorChain } : {}),
      ...(typeof d.orchestratorRotate === "boolean" ? { orchestratorRotate: d.orchestratorRotate } : {}),
      specialistRuntime: d.specialistRuntime,
      specialistModel: d.specialistModel,
      specialistEffort: d.specialistEffort,
      specialistRotate: d.specialistRotate,
      localModel: d.localModel,
      starterRequest: d.starterRequest,
      privateUseAcknowledged: d.privateUseAcknowledged,
    };
    const customFolder = (d.folder ?? "").trim();
    if (open.mode === "create") {
      name = "ada.project.create";
      body = createMode() === "app"
        ? { ...shared, goal: "create", kind: d.appKind, brief: d.brief, starterRequest: "", privateUseAcknowledged: false, ...(customFolder !== "" ? { folder: customFolder } : {}) }
        : { ...shared, kind: "reverse", targetPath: d.targetPath, targetKind: d.targetKind, ...(customFolder !== "" ? { folder: customFolder } : {}) };
    } else {
      name = "ada.project.save";
      body = { id: open.id, ...shared, targetKind: d.targetKind, targetPath: d.targetPath };
    }
  } else {
    const d = taskDraft();
    const permissionMode = d.permissionMode === "auto" ? "auto" : "safety";
    const ownProvider = d.provider.trim();
    const effectiveProvider = ownProvider !== "" ? ownProvider : inheritedTaskProvider(taskFormProjectId());
    const model = pairForDisplay(effectiveProvider, d.model).model;
    const shared = {
      title: d.title,
      provider: ownProvider === "" ? null : ownProvider,
      model,
      permissionMode,
      ...(permissionMode === "auto" ? { confirmAuto: true } : {}),
      inWork: d.inWork,
      pinned: d.pinned,
      archived: d.archived,
    };
    if (open.mode === "create") {
      name = "ada.task.create";
      // The shell derives the goal from the request; a create never posts one.
      body = { projectId: open.projectId, request: d.request, ...shared };
    } else {
      name = "ada.task.save";
      body = { id: open.id, ...shared };
    }
  }
  formError.set(null);
  saving.set(true);
  try {
    host.post(name, body);
  } catch {
    saving.set(false);
    formError.set({ message: t("work.error"), field: null });
    return;
  }
  // The shell always answers; this only catches a shell that is gone.
  setTimeout(() => {
    if (saving()) {
      saving.set(false);
      formError.set({ message: t("work.error"), field: null });
    }
  }, 15000);
}

function noticeFor(action: string): string {
  switch (action) {
    case "ada.project.create":
      return t("noticeProjectCreated");
    case "ada.project.save":
      return t("noticeProjectSaved");
    case "ada.task.create":
      return t("noticeTaskCreated");
    default:
      return t("noticeTaskSaved");
  }
}

/** A screen that owns some write answers (the task actions, the goal) takes them before the form does. */
const mutationHandlers: ((result: Mutation) => boolean)[] = [];

/** `handler` returns true when the mutation was its own; the form and the notices then never see it. */
export function addMutationHandler(handler: (result: Mutation) => boolean): void {
  mutationHandlers.push(handler);
}

/** The shell's answer: close the form and say so, or keep it open with the readable error. */
function onMutation(result: Mutation): void {
  if (!result.ok && result.action === "ada.task.save") clearPendingAgentsOf("task");
  if (!result.ok && result.action === "ada.project.save") clearPendingAgentsOf("project");
  if (mutationHandlers.some((handler) => handler(result))) return;
  if (onProjectWrite(result)) return;
  if (result.action === SETTINGS_SAVE || result.action === SETTINGS_IMPORT || result.action === SETTINGS_RESET) {
    onSettingsMutation(result);
    return;
  }
  if (PROVIDER_ACTIONS.includes(result.action)) {
    onProviderMutation(result);
    return;
  }
  if (SECRET_ACTIONS.includes(result.action)) {
    onSecretMutation(result);
    return;
  }
  const opens = result.action === "ada.task.create" && openAfterCreate() !== null;
  if (result.action === "ada.task.create") openAfterCreate.set(null);
  saving.set(false);
  if (!result.ok) {
    formError.set({ message: result.error, field: result.field });
    return;
  }
  form.set(null);
  formError.set(null);
  notice.set({ text: `${noticeFor(result.action)}: ${result.label}` });
  // The snapshot with the new row arrived first, so the selection can name it.
  if (result.action === "ada.project.create") {
    selectProject(result.id);
  } else if (result.action === "ada.task.create") {
    if (result.projectId !== null) selectProject(result.projectId);
    selectedTaskId.set(result.id);
    if (opens) {
      openTaskView(result.id);
      const request = snapshot().tasks.find((task) => task.id === result.id)?.request;
      if (request !== undefined && request !== "") {
        try {
          host.post("ada.chat.send", { taskId: result.id, text: request });
        } catch {
          // The task is open; the shell answers the send when the channel is there.
        }
      }
    }
  }
}

// ---- Settings: provider catalog, default selection and key management -------------------------
//
// The catalog, the saved default and the key presence all come from the snapshot. The only state
// kept here is which provider is being looked at, the model chosen for the default, and the key
// being typed. The key is posted once and the field is emptied at the same moment; it is never
// stored anywhere else, never part of the snapshot, a notice or an error message.

const PROVIDER_ACTIONS = ["ada.settings.provider.set", "ada.provider.key.set", "ada.provider.key.clear"];

/** A provider action failure, shown next to the control that caused it. */
export interface ProviderError {
  action: string;
  message: string;
  field: string | null;
}

const CREDENTIAL_SOURCE_KEYS: Record<CredentialSource, string> = {
  "settings-env": "credentials.source.settings-env",
  keyring: "credentials.source.keyring",
  env: "credentials.source.env",
  "cli-auth": "credentials.source.cli-auth",
  none: "credentials.source.none",
};

const CREDENTIAL_STATE_KEYS: Record<CredentialState, string> = {
  missing: "credentials.state.missing",
  present: "credentials.state.present",
  rejected: "credentials.state.rejected",
};

/** Localized non-secret name of a credential source; empty when the snapshot carries none. */
export function credentialSourceText(source: CredentialSource | null | undefined): string {
  if (source === null || source === undefined) return "";
  const key = CREDENTIAL_SOURCE_KEYS[source];
  return key === undefined ? "" : t(key);
}

/** Localized credential state word; empty when the snapshot carries none. */
export function credentialStateText(state: CredentialState | null | undefined): string {
  if (state === null || state === undefined) return "";
  const key = CREDENTIAL_STATE_KEYS[state];
  return key === undefined ? "" : t(key);
}

/** Whether the shell recorded the provider's credential as rejected. */
export function providerCredentialRejected(provider: Provider | null | undefined): boolean {
  return provider !== null && provider !== undefined && provider.credentialState === "rejected";
}

/** Source and rejected state for a provider as a localized Tip sentence (empty without a credential). */
export function credentialStatusTip(provider: Provider | null | undefined): string {
  if (provider === null || provider === undefined) return "";
  const source = credentialSourceText(provider.credentialSource);
  if (providerCredentialRejected(provider)) {
    const named = source !== "" ? source : t("credentials.source.none");
    return `${t("credentials.rejected.tip").replace("{source}", named)} ${t("credentials.fix.hint")}`;
  }
  if (source !== "") return t("credentials.source.tip").replace("{source}", source);
  return credentialStateText(provider.credentialState);
}

/** What blocks a turn while the credential is rejected, naming its non-secret source and the fix. */
export function credentialSendMessage(provider: Provider | null | undefined): string {
  if (!providerCredentialRejected(provider)) return "";
  const source = credentialSourceText(provider?.credentialSource);
  const named = source !== "" ? source : t("credentials.source.none");
  return t("credentials.rejected.send").replace("{source}", named);
}

/** The rejected credential sentence plus the in-place fix available on the Providers screen. */
export function credentialInPlaceMessage(provider: Provider | null | undefined): string {
  if (!providerCredentialRejected(provider)) return "";
  const source = credentialSourceText(provider?.credentialSource);
  const named = source !== "" ? source : t("credentials.source.none");
  return `${t("credentials.rejected.tip").replace("{source}", named)} ${t("credentials.rejected.fixHere")}`;
}

/** Only providers the snapshot marks usable (saved key, detected CLI or real local detection). */
export const providerAvailable = (provider: Provider | null | undefined): boolean =>
  provider !== null && provider !== undefined && !providerCredentialRejected(provider) && provider.available === true;

/** Providers the snapshot marks usable; readiness and skip decisions use these rows. */
export const availableProviderRows = (): Provider[] =>
  snapshot().providers.filter((provider) => providerAvailable(provider));

/** A provider is ready from the snapshot's availability/routes; a rejected credential is never ready. */
export function providerReady(provider: Provider | null | undefined): boolean {
  if (provider === null || provider === undefined) return false;
  if (providerCredentialRejected(provider)) return false;
  return provider.available === true || providerAccessRoutes(provider).length > 0;
}

const OPENCODE_ID = "opencode";
const COMMANDCODE_ID = "commandcode";

/** Whether a provider id is the OpenCode Zen entry whose free models are routed through the CLI. */
export const isOpenCodeProvider = (providerId: string | undefined): boolean => providerId === OPENCODE_ID;

/** Whether a provider id is the Command Code entry, which requires a real credential. */
export const isCommandCodeProvider = (providerId: string | undefined): boolean => providerId === COMMANDCODE_ID;

/** Maps a route token to the real route it names, or null when unknown/disabled. */
function accessToken(token: string): ModelRoute | null {
  const value = token.trim().toLowerCase();
  if (value === "key" || value === "console" || value === "http") return "key";
  if (value === "cli" || value === "code" || value === "opencode-cli") return "cli";
  return null;
}

/** The effective routes the shell reports for a provider; empty when it reports none. */
export function providerAccessRoutes(provider: Provider | null | undefined): ModelRoute[] {
  if (provider === null || provider === undefined) return [];
  const raw: unknown = provider.access;
  const out: ModelRoute[] = [];
  const add = (route: ModelRoute | null): void => {
    if (route !== null && !out.includes(route)) out.push(route);
  };
  const addText = (text: string): void => {
    for (const token of text.split(/[\s,/+|]+/)) {
      if (token === "" || token === "none" || token === "off" || token === "false") continue;
      if (token === "both" || token === "all") {
        add("key");
        add("cli");
        continue;
      }
      add(accessToken(token));
    }
  };
  if (typeof raw === "string") addText(raw);
  else if (Array.isArray(raw)) for (const item of raw) if (typeof item === "string") addText(item);
  else if (raw !== null && typeof raw === "object") {
    const record = raw as unknown as Record<string, unknown>;
    if (record.key === true || record.http === true || record.console === true) add("key");
    if (record.cli === true) add("cli");
  }
  return out;
}

/**
 * Whether the OpenCode CLI route is ready according to the snapshot: the provider's own `cliReady`
 * flag, else its `access` carrying `cli`, else the per-model `modelRoutes` fallback for the
 * OpenCode provider only. Never inferred from `keyRequired:false`/free ids, and never borrowed
 * from OpenCode for another provider.
 */
export function opencodeCliReady(provider?: Provider | null): boolean {
  const p = provider === undefined
    ? snapshot().providers.find((entry) => entry.id === OPENCODE_ID) ?? null
    : provider;
  if (p === null) return false;
  if (typeof p.cliReady === "boolean") return p.cliReady;
  if (providerAccessRoutes(p).includes("cli")) return true;
  if (p.id !== OPENCODE_ID) return false;
  const routes = snapshot().modelRoutes?.[OPENCODE_ID];
  return routes !== undefined && Object.values(routes).some((route) => route === "cli");
}

/**
 * Whether Command Code has a real credential reported by the snapshot (saved key or the `key`
 * access route). Presence of the binary alone never counts.
 */
export function commandCodeCredential(provider: Provider | null | undefined): boolean {
  if (provider === null || provider === undefined) return false;
  if (providerCredentialRejected(provider)) return false;
  if (provider.credentialState === "present") return true;
  if (provider.hasKey === true) return true;
  return providerAccessRoutes(provider).includes("key");
}

/**
 * Effective route for `(providerId, modelId)`: the snapshot's `modelRoutes` entry, else the known
 * OpenCode routes (free models need the CLI route; paid models need the Console key).
 */
export function modelRouteFor(providerId: string | undefined, modelId: string | undefined): ModelRoute | null {
  const provider = providerId ?? "";
  const model = modelId ?? "";
  if (provider === "" || model === "") return null;
  const explicit = snapshot().modelRoutes?.[provider]?.[model];
  if (explicit === "key" || explicit === "cli") return explicit;
  if (!isOpenCodeProvider(provider)) return null;
  const row = snapshot().providers.find((entry) => entry.id === provider);
  if (row === undefined) return null;
  if (modelFree(provider, model)) return opencodeCliReady(row) ? "cli" : null;
  return row.hasKey === true ? "key" : null;
}

/** Whether a rejected credential blocks this provider/model pair (a CLI route does not use the key). */
export function credentialBlocksModel(provider: Provider | null | undefined, model: string): boolean {
  if (provider === null || provider === undefined || !providerCredentialRejected(provider)) return false;
  const chosen = model.trim();
  if (chosen !== "" && modelRouteFor(provider.id, chosen) === "cli") return false;
  return true;
}

/**
 * Whether a provider's model can be offered right now: OpenCode free models only with the CLI
 * route ready; OpenCode paid models only with a saved Console key; Command Code only with a real
 * credential and an available provider; every other provider unchanged.
 */
export function modelOffered(provider: Provider, model: string): boolean {
  if (isOpenCodeProvider(provider.id)) {
    const route = modelRouteFor(provider.id, model);
    // The CLI free route is unchanged by a rejected Console key; the key route never offers.
    if (modelFree(provider.id, model)) return route === "cli" && opencodeCliReady(provider);
    if (providerCredentialRejected(provider)) return false;
    return provider.available === true && route === "key" && provider.hasKey === true;
  }
  if (providerCredentialRejected(provider)) return false;
  if (isCommandCodeProvider(provider.id)) {
    return provider.available === true && commandCodeCredential(provider);
  }
  return true;
}

const initialProvider = (): string => {
  const snap = params.snapshot ?? EMPTY;
  const saved = snap.providers.find((provider) => provider.id === snap.selectedProvider);
  return saved !== undefined ? saved.id : "";
};

const initialModel = (): string => {
  const snap = params.snapshot ?? EMPTY;
  const id = initialProvider();
  if (id === "" || snap.selectedProvider !== id || snap.selectedModel === "") return "";
  return pairModelValidIn(snap, id, snap.selectedModel) ? snap.selectedModel : "";
};

export const providerId = signal<string>(initialProvider());
export const modelDraft = signal<string>(initialModel());
export const keyDraft = signal("");
export const providerBusy = signal<string | null>(null);
export const providerError = signal<ProviderError | null>(null);

/** The last successful key save, so a models view can refresh once after a key is stored. */
export const providerKeySaved = signal<{ provider: string; nonce: number } | null>(null);
let providerKeySavedNonce = 0;

export const currentProvider = computed<Provider | null>(
  () => snapshot().providers.find((p) => p.id === providerId()) ?? null,
);

/** Whether the provider is the saved default (and the model with it). */
export const isSavedDefault = (): boolean =>
  snapshot().selectedProvider === providerId() && snapshot().selectedModel === modelDraft().trim();

export function selectProvider(id: string): void {
  const preset = snapshot().providers.find((p) => p.id === id);
  if (preset === undefined) return;
  const changed = providerId() !== id;
  providerId.set(id);
  // Changing provider never preselects a model: no defaultModel and no first model of the catalog.
  if (changed) modelDraft.set("");
  // A key typed for one provider must never be posted for another.
  keyDraft.set("");
  providerError.set(null);
}

/** Alt+Left / Alt+Right: the previous / next model of the provider's catalog list. */
export function cycleModel(step: number): void {
  const hidden = settings().hiddenModels as string[] ?? [];
  const models = (currentProvider()?.models ?? []).filter(m => !hidden.includes(`${providerId()}|${m}`) || m === modelDraft());
  if (models.length === 0) return;
  const at = models.indexOf(modelDraft());
  const next = at < 0 ? (step > 0 ? 0 : models.length - 1) : Math.min(models.length - 1, Math.max(0, at + step));
  modelDraft.set(models[next]);
  providerError.set(null);
}

function postProvider(action: string, body: Record<string, unknown>): void {
  providerError.set(null);
  providerBusy.set(action);
  try {
    host.post(action, body);
  } catch {
    providerBusy.set(null);
    providerError.set({ action, message: t("work.error"), field: null });
    return;
  }
  // The shell always answers; this only catches a shell that is gone.
  setTimeout(() => {
    if (providerBusy() === action) {
      providerBusy.set(null);
      providerError.set({ action, message: t("work.error"), field: null });
    }
  }, 15000);
}

/** Saves the chosen provider and model as the default (`ada.settings.provider.set`). */
export function saveDefault(): void {
  const preset = currentProvider();
  if (preset === null || providerBusy() !== null) return;
  // The shell validates availability and rejects an empty model with a readable error; First Run
  // guards its own Save so the rule there is never bypassed.
  notice.set(null);
  postProvider("ada.settings.provider.set", { provider: preset.id, model: modelDraft().trim() });
}

/** The Settings fields' `focus()` (Alt+K the key, Alt+M the free-text model), registered when they mount. */
const fieldFocus: Record<"key" | "model", (() => void) | null> = { key: null, model: null };

export function registerFieldFocus(name: "key" | "model", focus: (() => void) | null): void {
  fieldFocus[name] = focus;
}

/** Clears a field's focus closure only when it is the one still registered (its control unmounted). */
export function unregisterFieldFocus(name: "key" | "model", focus: (() => void) | null): void {
  if (focus !== null && fieldFocus[name] === focus) fieldFocus[name] = null;
}

function focusField(name: "key" | "model"): void {
  try {
    fieldFocus[name]?.();
  } catch {
    // the field of a screen or provider that is gone
  }
}

/** Sets the key of the selected provider. Nothing is posted while the keyring is unavailable. */
export function setKey(): void {
  const preset = currentProvider();
  if (preset === null || providerBusy() !== null) return;
  const action = "ada.provider.key.set";
  if (!snapshot().keyringStatus.available) {
    providerError.set({ action, message: t("credentials.keychainUnavailable"), field: "key" });
    return;
  }
  if (keyDraft().trim() === "") {
    providerError.set({ action, message: t("keyBlank"), field: "key" });
    return;
  }
  notice.set(null);
  const key = keyDraft();
  keyDraft.set("");
  postProvider(action, { provider: preset.id, key });
}

export function clearKey(): void {
  const preset = currentProvider();
  if (preset === null || providerBusy() !== null) return;
  const action = "ada.provider.key.clear";
  if (!snapshot().keyringStatus.available) {
    providerError.set({ action, message: t("keyringUnavailableNoClear"), field: "key" });
    return;
  }
  notice.set(null);
  keyDraft.set("");
  postProvider(action, { provider: preset.id });
}

/** Saves an API key for a named provider (e.g. a newly created/edited custom:<id> entry). */
export function saveProviderKey(provider: string, key: string): void {
  const trimmed = key.trim();
  if (provider === "" || trimmed === "" || providerBusy() !== null) return;
  const action = "ada.provider.key.set";
  if (!snapshot().keyringStatus.available) {
    providerError.set({ action, message: t("credentials.keychainUnavailable"), field: "key" });
    return;
  }
  notice.set(null);
  postProvider(action, { provider, key: trimmed });
}

export function isCustomProvider(provider: Pick<Provider, "id" | "custom">): boolean {
  return provider.custom === true || provider.id.startsWith("custom:");
}

/** Built-in and custom provider ids available for project/task selection. */
export function availableProviderIds(current = ""): string[] {
  const ids = [...snapshot().choices.providers];
  for (const p of snapshot().providers) {
    if (!ids.includes(p.id)) ids.push(p.id);
  }
  if (current !== "" && !ids.includes(current)) ids.push(current);
  return ids;
}

function keyMutationError(error: string, clearing: boolean): string {
  if (!error.startsWith("keyring backend:")) return error;
  return clearing ? t("keyringUnavailableNoClear") : t("credentials.keychainUnavailable");
}

function onProviderMutation(result: Mutation): void {
  providerBusy.set(null);
  if (!result.ok) {
    const message = keyMutationError(result.error, result.action === "ada.provider.key.clear");
    providerError.set({ action: result.action, message, field: result.field });
    return;
  }
  providerError.set(null);
  const snap = snapshot();
  if (result.action === "ada.settings.provider.set") {
    notice.set({ text: `${t("noticeDefaultSaved")}: ${result.label} / ${snap.selectedModel}` });
    // A valid explicit selection clears the First Run skip mark.
    if (settings().orchestratorSkipped === true) saveSettings({ orchestratorSkipped: false });
  } else if (result.action === "ada.provider.key.set") {
    notice.set({ text: `${t("noticeKeySet")}: ${result.label}` });
    providerKeySaved.set({ provider: result.id, nonce: ++providerKeySavedNonce });
  } else {
    notice.set({ text: `${t("noticeKeyCleared")}: ${result.label}` });
  }
}

// ---- Integration and asset secrets ------------------------------------------------------------
//
// One draft per slot, typed into a masked input. A draft is posted once and emptied at the same
// moment. Presence comes from `snapshot().secrets` (`true`, `false`, or `null` when the keyring
// could not be read); the stored value never reaches the views and the settings document never
// holds it. The account is derived by the shell from the slot id, so only an allowed id is posted.

export const SECRET_SLOTS = ["context7", "fal", "higgsfield", "elevenlabs", "forgejo.token"] as const;
export type SecretSlot = (typeof SECRET_SLOTS)[number];
const SECRET_ACTIONS = ["ada.secret.key.set", "ada.secret.key.clear"];

export interface SecretError {
  slot: string;
  action: string;
  message: string;
}

const draftSignal = () => signal("");
export const secretDrafts: Record<SecretSlot, ReturnType<typeof draftSignal>> = {
  context7: signal(""),
  fal: signal(""),
  higgsfield: signal(""),
  elevenlabs: signal(""),
  "forgejo.token": signal(""),
};
/** `<action>:<slot>` of the secret write in flight, or `null`. */
export const secretBusy = signal<string | null>(null);
export const secretError = signal<SecretError | null>(null);

/** `true` configured, `false` not set, `null` unknown (keyring unreadable or an old snapshot). */
export const secretPresence = (slot: SecretSlot): boolean | null => snapshot().secrets?.[slot] ?? null;

function postSecret(action: string, slot: SecretSlot, body: Record<string, unknown>): void {
  secretError.set(null);
  const busy = `${action}:${slot}`;
  secretBusy.set(busy);
  try {
    host.post(action, body);
  } catch {
    secretBusy.set(null);
    secretError.set({ slot, action, message: t("work.error") });
    return;
  }
  setTimeout(() => {
    if (secretBusy() === busy) {
      secretBusy.set(null);
      secretError.set({ slot, action, message: t("work.error") });
    }
  }, 15000);
}

/** Sets the slot's key (`ada.secret.key.set`). Nothing is posted while the keyring is unavailable. */
export function setSecret(slot: SecretSlot): void {
  if (secretBusy() !== null) return;
  const action = "ada.secret.key.set";
  if (!snapshot().keyringStatus.available) {
    secretError.set({ slot, action, message: t("credentials.keychainUnavailable") });
    return;
  }
  const key = secretDrafts[slot]();
  if (key.trim() === "") {
    secretError.set({ slot, action, message: t("keyBlank") });
    return;
  }
  notice.set(null);
  secretDrafts[slot].set("");
  postSecret(action, slot, { slot, key });
}

export function clearSecret(slot: SecretSlot): void {
  if (secretBusy() !== null) return;
  const action = "ada.secret.key.clear";
  if (!snapshot().keyringStatus.available) {
    secretError.set({ slot, action, message: t("keyringUnavailableNoClear") });
    return;
  }
  notice.set(null);
  secretDrafts[slot].set("");
  postSecret(action, slot, { slot });
}

function onSecretMutation(result: Mutation): void {
  const pending = secretBusy();
  const prefix = `${result.action}:`;
  if (pending === null || !pending.startsWith(prefix)) return;
  secretBusy.set(null);
  if (!result.ok) {
    const message = keyMutationError(result.error, result.action === "ada.secret.key.clear");
    secretError.set({ slot: pending.slice(prefix.length), action: result.action, message });
    return;
  }
  secretError.set(null);
  notice.set({ text: `${result.action === "ada.secret.key.set" ? t("noticeKeySet") : t("noticeKeyCleared")}: ${result.label}` });
}

// ---- Settings: the grouped shell and the settings document ------------------------------------
//
// The document comes from the snapshot (`snapshot().settings`); the views read it through
// `setting*()` and change it with `saveSettings`, which posts the whole document (`ada.settings.save`).
// The shell validates and writes it, answers with a fresh snapshot and then `ada.mutation`. Until
// that answer arrives the edit is held in `pending`, so a control shows what was just pressed and
// two quick edits never lose one another. `ada.settings.import` and `ada.settings.reset` answer
// through the same channel, and the imported or default document arrives in the snapshot before
// the answer: they are this page's writes too, never the draft form's.

export const SETTINGS_SAVE = "ada.settings.save";
/** The two writes that replace the whole document: the shell picks a file, or applies the defaults. */
export const SETTINGS_IMPORT = "ada.settings.import";
export const SETTINGS_RESET = "ada.settings.reset";

/** Consolidated top-level Settings sections (6) with their horizontal sub-tabs. */
export interface SettingsTopSection {
  id: string;
  tabs: string[];
}

export const SETTINGS_TOP_SECTIONS: SettingsTopSection[] = [
  { id: "general", tabs: ["general", "appearance", "chat", "notifications", "shortcuts"] },
  { id: "models", tabs: ["models", "specialist"] },
  { id: "builder", tabs: ["builder", "motores", "assets"] },
  { id: "integrations", tabs: ["integrations", "plugins"] },
  { id: "usage", tabs: ["usage", "projects", "sessions"] },
  { id: "about", tabs: ["about"] },
];

/** Resolves any legacy section ID to its consolidated top section and sub-tabs. */
export function settingsRoute(id: string): { top: string; sub: string; tabs: string[] } {
  if (id === "debug") {
    return { top: "about", sub: "about", tabs: ["about"] };
  }
  for (const section of SETTINGS_TOP_SECTIONS) {
    if (section.tabs.includes(id)) {
      return { top: section.id, sub: id, tabs: section.tabs };
    }
  }
  const fallback = SETTINGS_TOP_SECTIONS[0];
  return { top: fallback.id, sub: fallback.tabs[0], tabs: fallback.tabs };
}

/** The sections in the legacy order, by group. Kept for backward compatibility with tests and deep-links. */
export const SETTINGS_GROUPS: { id: string; sections: string[] }[] = [
  { id: "General", sections: ["general", "appearance", "chat", "notifications", "shortcuts", "usage", "about", "debug"] },
  { id: "Workspace", sections: ["models", "motores", "specialist", "projects", "sessions"] },
  { id: "Builder", sections: ["builder", "assets"] },
  { id: "Extensions", sections: ["integrations", "plugins"] },
  // Malware Lab belongs to the CSH plugin. The section and its settings page are added only
  // when that plugin is active; until then there is no Malware entry in Settings.
];

export const SETTINGS_SECTIONS: string[] = SETTINGS_TOP_SECTIONS.flatMap((section) => section.tabs);

const initialSection = (): string => {
  const raw = typeof params.settingsSection === "string" ? params.settingsSection : "";
  if (raw === "debug") return "debug";
  return SETTINGS_SECTIONS.includes(raw) ? raw : "general";
};

export const settingsSection = signal<string>(initialSection());

/** Whether the Models section (the provider catalog and key forms) is the one showing. */
/** Opens the previous or next Settings section. */
export function moveSection(step: number): void {
  if (screen() !== "settings") return;
  const at = SETTINGS_SECTIONS.indexOf(settingsSection());
  const next = Math.min(SETTINGS_SECTIONS.length - 1, Math.max(0, at + step));
  settingsSection.set(SETTINGS_SECTIONS[next]);
}

export const inModels = (): boolean => screen() === "settings" && settingsSection() === "models";

/** Opens Settings on the Models section (the local-engine link of the Resources catalog). */
export function openModelsSettings(): void {
  settingsSection.set("models");
  go("settings");
}

/** Whether the Chat settings Advanced block is expanded (the background-inference switch lives there). */
export const chatAdvancedOpen = signal<boolean>(false);

/** Opens Settings on the Chat section with its Advanced block expanded to the background-inference switch. */
export function openChatExperience(): void {
  chatAdvancedOpen.set(true);
  settingsSection.set("chat");
  go("settings");
}

export const settingsStatus = signal<"idle" | "saving" | "saved">("idle");
export const settingsError = signal<{ message: string; field: string | null } | null>(null);

const pending = signal<Record<string, unknown>>({});
let settingsInflight = 0;
let savedTimer: ReturnType<typeof setTimeout> | null = null;

/** The document as shown: the snapshot's plus the edits still waiting for the shell's answer. */
export const settings = computed<SettingsDoc>((previous) => {
  const next = { ...snapshot().settings, ...pending() };
  return previous === undefined ? next : shareJson(previous, next);
});

export const settingBool = (key: string): boolean => settings()[key] === true;
export const settingNum = (key: string): number => {
  const value = settings()[key];
  return typeof value === "number" ? value : 0;
};
export const settingStr = (key: string): string => {
  const value = settings()[key];
  return typeof value === "string" ? value : "";
};

/**
 * The active model of the local provider: the saved default when local is selected, else the
 * `localModel` setting as fallback. Both paths are one selection.
 */
export function localModelSelection(): string {
  const snap = snapshot();
  if (snap.selectedProvider === "local" && snap.selectedModel.trim() !== "") return snap.selectedModel.trim();
  const provider = settingStr("provider").trim();
  const model = settingStr("model").trim();
  if (provider === "local" && model !== "") return model;
  return settingStr("localModel").trim();
}

// ---- The composer's model palette: favorites, recents and hidden models -----------------------
//
// Three lists of `provider|model` keys inside `app.settings`, saved through `saveSettings` like
// every other preference: they survive a restart without a `localStorage`, which this host does
// not have. `modelFavorites` keeps the order in which they were marked, `modelRecents` the last
// eight used (newest first, never twice) and `hiddenModels` the models the picker's eye removed.
// `hiddenModels` is the legacy key: the composer palette and Settings -> Models share it, so a
// model hidden in one is hidden in the other.

/** The key of one model in the palette's lists: `provider|model`, as the legacy picker wrote it. */
export const modelKey = (provider: string, model: string): string => `${provider}|${model}`;

const modelList = (value: unknown): string[] =>
  Array.isArray(value) ? value.filter((item): item is string => typeof item === "string") : [];

export const modelFavorites = (): string[] => modelList(settings().modelFavorites);
export const modelRecents = (): string[] => modelList(settings().modelRecents);
/** The models hidden from every picker, as the Settings Models switches already stored them. */
export const hiddenModels = (): string[] => modelList(settings().hiddenModels);

/**
 * Bumped by every edit of those lists. A mounted picker reads it, so a star or an eye redraws its
 * sections at once; the document itself arrives with the shell's snapshot as every setting does.
 */
export const modelPrefsRevision = signal(0);

/** Marks or unmarks a model as a favorite; the newest one leads, at most 32. */
export function toggleModelFavorite(provider: string, model: string): void {
  const key = modelKey(provider, model);
  const current = modelFavorites();
  const next = current.includes(key) ? current.filter((entry) => entry !== key) : [key, ...current].slice(0, 32);
  saveSettings({ modelFavorites: next });
  modelPrefsRevision.set(modelPrefsRevision() + 1);
}

/** Records a chosen model as the most recent one: eight at most, newest first and never twice. */
export function rememberModel(provider: string, model: string): void {
  const key = modelKey(provider, model);
  const next = [key, ...modelRecents().filter((entry) => entry !== key)].slice(0, 8);
  saveSettings({ modelRecents: next });
  modelPrefsRevision.set(modelPrefsRevision() + 1);
}

/** Hides a model or brings it back, in the same `hiddenModels` list the Settings switches edit. */
export function toggleModelHidden(provider: string, model: string): void {
  const key = modelKey(provider, model);
  const current = hiddenModels();
  saveSettings({ hiddenModels: current.includes(key) ? current.filter((entry) => entry !== key) : [...current, key] });
  modelPrefsRevision.set(modelPrefsRevision() + 1);
}

/** Density and the animation switch are applied by the views themselves. */
export const compact = computed((): boolean => settingStr("density") === "compact");
export const animated = computed((): boolean => settingBool("uiAnimations") && !reduceMotion());

/** Saves `patch` over the document. The shell is the only writer; this only posts. */
export function saveSettings(patch: Record<string, unknown>): void {
  pending.set({ ...pending(), ...patch });
  settingsError.set(null);
  settingsStatus.set("saving");
  settingsInflight += 1;
  try {
    host.post(SETTINGS_SAVE, { ...snapshot().settings, ...pending() });
  } catch {
    settingsInflight -= 1;
    pending.set({});
    settingsStatus.set("idle");
    settingsError.set({ message: t("work.error"), field: null });
    return;
  }
  // The shell always answers; this only catches a shell that is gone.
  const sentAt = settingsInflight;
  setTimeout(() => {
    if (settingsStatus() === "saving" && settingsInflight >= sentAt && settingsInflight > 0) {
      settingsInflight = 0;
      pending.set({});
      settingsStatus.set("idle");
      settingsError.set({ message: t("work.error"), field: null });
    }
  }, 15000);
}

/**
 * Alt+T / Alt+D / Alt+F step the theme, the density and the interface size while Appearance is
 * open. Tab reaches the shell's rail first, so these are the keyboard path to those controls.
 */
export function cycleAppearance(field: string, options: readonly (string | number)[]): void {
  if (screen() !== "settings" || settingsSection() !== "appearance" || options.length === 0) return;
  const at = options.findIndex((option) => option === settings()[field]);
  saveSettings({ [field]: options[(at + 1) % options.length] });
}

function onSettingsMutation(result: Mutation): void {
  // Closing the import dialog writes nothing: the legacy answered `null`, so the card kept its
  // state and no notice or error appeared. Any other pending edit is left to its own answer.
  if (result.ok && result.cancelled) return;
  settingsInflight = Math.max(0, settingsInflight - 1);
  if (settingsInflight === 0) pending.set({});
  if (!result.ok) {
    settingsError.set({ message: result.error, field: result.field });
    if (settingsInflight === 0) settingsStatus.set("idle");
    return;
  }
  if (settingsInflight > 0) return;
  settingsStatus.set("saved");
  settingsError.set(null);
  if (savedTimer !== null) clearTimeout(savedTimer);
  // The confirmation is a glance, not a permanent label: it fades a few seconds after the last save.
  savedTimer = setTimeout(() => {
    if (settingsStatus() === "saved") settingsStatus.set("idle");
  }, 4000);
}

/** Providers in the snapshot's order: the catalog and keyboard navigation share it. */
export function orderedProviderRows(): Provider[] {
  return snapshot().providers.slice();
}
