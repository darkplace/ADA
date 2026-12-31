import { host, signal } from "nsh";
import { BUILTIN_TEMPLATES, IDEA_COUNTS } from "./i18n-templates";
import { addMutationHandler, lang, notice, saveSettings, selectedProjectId, selectedTaskId, settings, snapshot, t } from "./store";
import type { Mutation, Project, ProjectSpecEvent } from "./types";

// What the project page adds to the legacy composer: the prompt library (starters, the templates
// saved in settings and the favorites) and the deletion of the project. The views only collect
// values and post: the shell validates, writes and answers with a snapshot and a mutation.

// ---- The prompt library -----------------------------------------------------------------------

/** One template, as the legacy `TaskTemplate` and as `settings.templates` stores it. */
export interface TaskTemplate {
  id: string;
  name: string;
  goal: string;
  targetKind: string;
  request: string;
  createdAt: number;
}

/** The values a template names with `{{project}}`, `{{target}}`, `{{path}}`, `{{kind}}` and `{{goal}}`. */
export interface TemplateVars {
  project: string;
  target: string;
  path: string;
  kind: string;
  goal: string;
}

/** The legacy keeps 200 saved templates at most, the newest first. */
export const LIBRARY_CAP = 200;

/** The legacy `applyTemplate`: the placeholders are the project's own values. */
export function applyTemplate(text: string, vars: TemplateVars): string {
  return text.replace(/\{\{\s*(project|target|path|kind|goal)\s*\}\}/g, (_match: string, key: keyof TemplateVars) => vars[key] ?? "");
}

/** The legacy fills `target` with the project's name. `goalName` is the goal as the page names it. */
export function varsOf(p: Project, goalName: string): TemplateVars {
  return { project: p.name, target: p.name, path: p.targetPath, kind: p.targetKind, goal: goalName };
}

const isTemplate = (value: unknown): value is TaskTemplate => {
  const v = value as Record<string, unknown> | null;
  return typeof v === "object" && v !== null && typeof v.id === "string" && typeof v.name === "string" && typeof v.request === "string";
};

/** The templates saved in settings; an entry that is not a template is ignored, never rewritten. */
export function savedTemplates(): TaskTemplate[] {
  const raw = settings().templates;
  if (!Array.isArray(raw)) return [];
  return raw.filter(isTemplate).map((entry) => ({
    ...entry,
    goal: typeof entry.goal === "string" ? entry.goal : "any",
    targetKind: typeof entry.targetKind === "string" ? entry.targetKind : "any",
    createdAt: typeof entry.createdAt === "number" ? entry.createdAt : 0,
  }));
}

export function favoriteIds(): string[] {
  const raw = settings().templateFavorites;
  return Array.isArray(raw) ? raw.filter((id): id is string => typeof id === "string") : [];
}

/** The built-in entries that depend on the host detecting both Sculta and Blender. */
const GAME_ASSET_STARTER_ID = "create:game-3d-assets";
const GAME_ASSET_IDEA_KEY = "idea.create.8";

/** True only when the host snapshot reports both local 3D asset tools available. */
export function gameAssetsLocalReady(): boolean {
  return snapshot().gameAssets?.localReady === true;
}

/** The starters in the page's language; entries that need local 3D tooling are hidden until detected. */
export function starterTemplates(): TaskTemplate[] {
  const ready = gameAssetsLocalReady();
  return BUILTIN_TEMPLATES.filter((starter) => ready || starter.id !== GAME_ASSET_STARTER_ID).map((starter) => {
    const key = `template.${starter.id.replace(/:/g, ".")}`;
    return {
      id: `builtin:${starter.id}`,
      name: t(`${key}.name`),
      goal: starter.goal,
      targetKind: starter.targetKind,
      request: t(`${key}.request`),
      createdAt: 0,
    };
  });
}

export const isStarter = (id: string): boolean => id.startsWith("builtin:") || id.startsWith("pack:");

export type TemplateScope = "goal" | "all";

export const pickerOpen = signal(false);
export const pickerQuery = signal("");
export const pickerScope = signal<TemplateScope>("goal");
export const pickerName = signal("");

/** The legacy `templateMatches`: `any` fits every goal and every target kind. */
export const templateMatches = (tpl: TaskTemplate, goal: string, kind: string): boolean =>
  (tpl.goal === "any" || tpl.goal === goal) && (tpl.targetKind === "any" || tpl.targetKind === kind);

/** What the picker lists: favorites first, then the starters, then by name, as the legacy orders it. */
export function shownTemplates(p: Project): TaskTemplate[] {
  const query = pickerQuery().trim().toLowerCase();
  const favorites = new Set(favoriteIds());
  return [...starterTemplates(), ...savedTemplates()]
    .filter((tpl) => pickerScope() === "all" || templateMatches(tpl, p.goal, p.targetKind))
    .filter((tpl) => query === "" || `${tpl.name}\n${tpl.request}\n${tpl.goal}\n${tpl.targetKind}`.toLowerCase().includes(query))
    .sort(
      (a, b) =>
        Number(favorites.has(b.id)) - Number(favorites.has(a.id)) ||
        Number(b.id.startsWith("builtin:")) - Number(a.id.startsWith("builtin:")) ||
        (a.name < b.name ? -1 : a.name > b.name ? 1 : 0),
    );
}

/** The requests the legacy suggests under the box for a goal; a goal it never named has none. */
export function ideasOf(goal: string): string[] {
  const out: string[] = [];
  const ready = gameAssetsLocalReady();
  for (let i = 0; i < (IDEA_COUNTS[goal] ?? 0); i += 1) {
    const key = `idea.${goal}.${i}`;
    if (!ready && key === GAME_ASSET_IDEA_KEY) continue;
    out.push(t(key));
  }
  return out;
}

let created = 0;

/** Writes `settings.templates` and `settings.templateFavorites`: the shell is the only writer. */
function saveLibrary(templates: TaskTemplate[], favorites: string[]): void {
  saveSettings({ templates, templateFavorites: favorites });
}

/** Saves the request as a template of this project's goal and target kind, newest first. */
export function saveTemplate(p: Project, name: string, request: string): void {
  const text = request.trim();
  if (text === "") return;
  created += 1;
  const template: TaskTemplate = {
    id: `tpl-${Date.now().toString(36)}-${created}`,
    name: (name.trim() || text.slice(0, 60)).slice(0, 120),
    goal: p.goal,
    targetKind: p.targetKind,
    request: text,
    createdAt: Date.now(),
  };
  saveLibrary([template, ...savedTemplates()].slice(0, LIBRARY_CAP), favoriteIds());
  pickerName.set("");
}

export function deleteTemplate(id: string): void {
  saveLibrary(
    savedTemplates().filter((tpl) => tpl.id !== id),
    favoriteIds().filter((favorite) => favorite !== id),
  );
}

export function toggleFavorite(id: string): void {
  const favorites = favoriteIds();
  saveLibrary(savedTemplates(), favorites.includes(id) ? favorites.filter((favorite) => favorite !== id) : [id, ...favorites]);
}

// ---- Template library import / export ---------------------------------------------------------

export const templateIoBusy = signal<"export" | "import" | null>(null);
export const templateIoError = signal<string | null>(null);

let templateCreatedSeq = 0;

/** Validates a parsed JSON value into sanitized TaskTemplate entries. */
function parseImportedTemplates(parsed: unknown): TaskTemplate[] | null {
  if (!Array.isArray(parsed)) return null;
  const out: TaskTemplate[] = [];
  const now = Date.now();
  for (const item of parsed) {
    if (typeof item !== "object" || item === null || Array.isArray(item)) continue;
    const rec = item as Record<string, unknown>;
    const name = typeof rec.name === "string" ? rec.name.trim() : "";
    const request = typeof rec.request === "string" ? rec.request.trim() : "";
    if (!name || !request || name.length > 120 || request.length > 20_000) continue;
    templateCreatedSeq += 1;
    out.push({
      id: typeof rec.id === "string" && rec.id.trim() !== "" && !isStarter(rec.id) ? rec.id.trim() : `tpl-import-${now.toString(36)}-${templateCreatedSeq}`,
      name,
      goal: typeof rec.goal === "string" && rec.goal.trim() !== "" ? rec.goal.trim() : "any",
      targetKind: typeof rec.targetKind === "string" && rec.targetKind.trim() !== "" ? rec.targetKind.trim() : "any",
      request,
      createdAt: typeof rec.createdAt === "number" && Number.isFinite(rec.createdAt) ? rec.createdAt : now,
    });
  }
  return out;
}

/** Exports saved templates via the host save dialog (`ada.fs.pickSave` -> `ada.fs.writeText`). */
export function exportTemplates(): void {
  if (templateIoBusy() !== null || savedTemplates().length === 0) return;
  templateIoError.set(null);
  templateIoBusy.set("export");
  try {
    host.post("ada.fs.pickSave", {
      title: t("prompt.export"),
      suggestedName: "ada-templates.json",
      filters: ["json"],
    });
  } catch {
    templateIoBusy.set(null);
    templateIoError.set(t("work.error"));
  }
}

/** Imports saved templates from a user-picked JSON file (`ada.fs.pickFile` -> `ada.fs.readText`). */
export function importTemplates(): void {
  if (templateIoBusy() !== null) return;
  templateIoError.set(null);
  templateIoBusy.set("import");
  try {
    host.post("ada.fs.pickFile", {
      title: t("prompt.import"),
      multiple: false,
      filters: ["json"],
    });
  } catch {
    templateIoBusy.set(null);
    templateIoError.set(t("work.error"));
  }
}

/** Wires template library import/export responses (`ada.fs.picked`, `ada.fs.written`, `ada.fs.read`). Call once at root. */
export function connectTemplateLibraryIo(): void {
  let pendingImportToken: string | null = null;
  host.on<{ action?: unknown; token?: unknown; tokens?: unknown; cancelled?: unknown; error?: unknown }>("ada.fs.picked", (data) => {
    const mode = templateIoBusy();
    if (mode === "export" && data?.action === "ada.fs.pickSave") {
      if (typeof data.error === "string" && data.error !== "") {
        templateIoBusy.set(null);
        templateIoError.set(data.error);
        return;
      }
      if (data.cancelled === true) {
        templateIoBusy.set(null);
        return;
      }
      if (typeof data.token !== "string" || data.token === "") {
        templateIoBusy.set(null);
        templateIoError.set(t("work.error"));
        return;
      }
      host.post("ada.fs.writeText", { token: data.token, text: JSON.stringify(savedTemplates(), null, 2) });
      return;
    }
    if (mode === "import" && data?.action === "ada.fs.pickFile") {
      if (typeof data.error === "string" && data.error !== "") {
        pendingImportToken = null;
        templateIoBusy.set(null);
        templateIoError.set(data.error);
        return;
      }
      if (data.cancelled === true) {
        pendingImportToken = null;
        templateIoBusy.set(null);
        return;
      }
      const token = typeof data.token === "string" && data.token !== ""
        ? data.token
        : Array.isArray(data.tokens)
          ? data.tokens.find((entry): entry is string => typeof entry === "string" && entry !== "")
          : undefined;
      if (!token) {
        pendingImportToken = null;
        templateIoBusy.set(null);
        templateIoError.set(t("work.error"));
        return;
      }
      pendingImportToken = token;
      host.post("ada.fs.readText", { token });
    }
  });
  host.on<{ token?: unknown; ok?: unknown; text?: unknown; error?: unknown }>("ada.fs.read", (data) => {
    if (templateIoBusy() !== "import") return;
    if (pendingImportToken !== null && typeof data?.token === "string" && data.token !== pendingImportToken) return;
    pendingImportToken = null;
    templateIoBusy.set(null);
    if (data?.ok !== true || typeof data.text !== "string") {
      templateIoError.set(typeof data?.error === "string" && data.error !== "" ? data.error : t("work.error"));
      return;
    }
    try {
      const parsed = JSON.parse(data.text) as unknown;
      const entries = parseImportedTemplates(parsed);
      if (entries === null || entries.length === 0) {
        templateIoError.set(t("assets.workflowInvalid"));
        return;
      }
      const existing = savedTemplates();
      const byId = new Set(entries.map((e) => e.id));
      saveLibrary([...entries, ...existing.filter((e) => !byId.has(e.id))].slice(0, LIBRARY_CAP), favoriteIds());
      templateIoError.set(null);
    } catch {
      templateIoError.set(t("assets.workflowInvalid"));
    }
  });
  host.on<{ ok?: unknown; error?: unknown }>("ada.fs.written", (data) => {
    if (templateIoBusy() !== "export") return;
    templateIoBusy.set(null);
    if (data?.ok === false) {
      templateIoError.set(typeof data.error === "string" && data.error !== "" ? data.error : t("work.error"));
    }
  });
}

// ---- Spec and ADR (automatic; shown only in Details) -----------------------------------------

export interface ProjectSpecView {
  present: boolean;
  specPath: string;
  adrPath: string;
  generating: boolean;
  /** null when the last automatic generation has not failed. */
  error: string | null;
}

/** Latest `ada.project.spec` notice per project; the next snapshot clears it and is authoritative. */
export const projectSpecEvents = signal<Record<string, ProjectSpecEvent>>({});

const specText = (value: unknown): string => (typeof value === "string" ? value.trim() : "");

/** Request id of a Retry post still waiting for its `ada.project.spec` notice, per project. */
export const specRetryPending = signal<Record<string, string>>({});

/** The prefix the host uses when the model answered with no usable content. */
const EMPTY_SPEC_PREFIX = "the model returned an empty spec";

/** Whether the host error is the empty-model failure, so Details shows the friendly copy. */
export function isEmptyModelSpecError(error: string): boolean {
  return error.trim().toLowerCase().startsWith(EMPTY_SPEC_PREFIX);
}

/** Combines the snapshot's `project.spec` with the latest completion notice for Details. */
export function projectSpecView(project: Project): ProjectSpecView {
  const spec = project.spec;
  const event = projectSpecEvents()[project.id];
  const terminal = event !== undefined && typeof event.ok === "boolean";
  const pending = specRetryPending()[project.id] !== undefined;
  const generating = (!terminal && spec?.generating === true) || pending;
  const eventOk = terminal && event.ok === true;
  const eventFailed = terminal && event.ok === false;
  const present = spec?.present === true || eventOk;
  const specPath = specText(spec?.specPath) || (eventOk ? specText(event.specPath) : "");
  const adrPath = specText(spec?.adrPath) || (eventOk ? specText(event.adrPath) : "");
  let error: string | null = null;
  if (!present) {
    if (eventFailed) error = specText(event.error);
    else if (typeof spec?.error === "string") error = spec.error;
  }
  return { present, specPath, adrPath, generating, error };
}

let specRetrySeq = 0;

function clearSpecRetry(id: string): void {
  const current = specRetryPending();
  if (current[id] === undefined) return;
  const next = { ...current };
  delete next[id];
  specRetryPending.set(next);
}

/** Posts a Retry for the failed automatic Spec without `overwrite`: the host reuses its brief. */
export function retryProjectSpec(id: string): void {
  const project = snapshot().projects.find((p) => p.id === id);
  if (project === undefined) return;
  if (specRetryPending()[id] !== undefined) return;
  const view = projectSpecView(project);
  if (view.present || view.generating) return;
  specRetrySeq += 1;
  const requestId = `spec-retry-${Date.now().toString(36)}-${specRetrySeq}`;
  specRetryPending.set({ ...specRetryPending(), [id]: requestId });
  try {
    host.post("ada.project.spec", { requestId, projectId: id, language: lang() });
  } catch {
    clearSpecRetry(id);
    projectSpecEvents.set({ ...projectSpecEvents(), [id]: { projectId: id, ok: false, error: t("work.error") } });
  }
}

let specConnected = false;

/** Wires the `ada.project.spec` notice so Details reflects automatic generation when it ends. */
export function connectProjectSpec(): void {
  if (specConnected) return;
  specConnected = true;
  host.on<ProjectSpecEvent & { requestId?: unknown }>("ada.project.spec", (event) => {
    let projectId = specText(event?.projectId);
    const requestId = specText(event?.requestId);
    if (requestId !== "") {
      const matched = Object.entries(specRetryPending()).find(([, pending]) => pending === requestId)?.[0];
      if (matched !== undefined) {
        if (projectId === "") projectId = matched;
        clearSpecRetry(matched);
      }
    }
    if (projectId === "") return;
    let normalized: ProjectSpecEvent = event;
    if (typeof event.ok !== "boolean") {
      if (event.code === "exists") {
        normalized = { ...event, projectId, ok: true, specPath: specText(event.specPath) || "docs/spec.md" };
      } else if (typeof event.error === "string") {
        normalized = { ...event, projectId, ok: false };
      } else {
        return;
      }
    } else {
      normalized = { ...event, projectId };
    }
    projectSpecEvents.set({ ...projectSpecEvents(), [projectId]: normalized });
  });
  host.on("ada.snapshot", () => {
    if (Object.keys(projectSpecEvents()).length > 0) projectSpecEvents.set({});
  });
}

// ---- Delete project ---------------------------------------------------------------------------

export const ANSWER_WINDOW_MS = 15000;

/** The project whose deletion waits for the confirmation dialog. */
export const deleteProjectTarget = signal<string | null>(null);
export const deleteProjectBusy = signal(false);
export const deleteProjectError = signal<string | null>(null);

let deleteTimer: ReturnType<typeof setTimeout> | null = null;

function deleteIdle(): void {
  if (deleteTimer !== null) clearTimeout(deleteTimer);
  deleteTimer = null;
  deleteProjectBusy.set(false);
}

/** Opens the dialog; nothing is posted before the confirmation. */
export function requestProjectDelete(id: string): void {
  deleteProjectError.set(null);
  deleteProjectTarget.set(id);
}

export function cancelProjectDelete(): void {
  if (deleteProjectBusy()) return;
  deleteProjectTarget.set(null);
  deleteProjectError.set(null);
}

/** Posts `ada.project.delete`. The dialog stays open until the shell answers: its refusal is shown in it. */
export function confirmProjectDelete(): void {
  const id = deleteProjectTarget();
  if (id === null || deleteProjectBusy()) return;
  deleteProjectError.set(null);
  deleteProjectBusy.set(true);
  try {
    host.post("ada.project.delete", { id });
  } catch {
    deleteIdle();
    deleteProjectError.set(t("work.error"));
    return;
  }
  deleteTimer = setTimeout(() => {
    if (!deleteProjectBusy()) return;
    deleteIdle();
    deleteProjectError.set(t("work.error"));
  }, ANSWER_WINDOW_MS);
}

/** After the shell's answer the snapshot no longer lists the project: pick another one, or none. */
function selectAfterDelete(id: string): void {
  const rest = snapshot().projects.filter((p) => p.id !== id);
  if (selectedProjectId() === id || !rest.some((p) => p.id === selectedProjectId())) {
    selectedProjectId.set(rest[0]?.id ?? null);
    selectedTaskId.set(null);
  }
}

addMutationHandler((result: Mutation) => {
  if (result.action !== "ada.project.delete") return false;
  deleteIdle();
  if (!result.ok) {
    deleteProjectError.set(result.error);
    return true;
  }
  deleteProjectTarget.set(null);
  deleteProjectError.set(null);
  selectAfterDelete(result.id);
  notice.set({ text: `${t("pvDeleted")}: ${result.label}` });
  return true;
});
