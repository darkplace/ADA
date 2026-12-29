import { computed, effect, host, signal } from "nsh";
import {
  ASSET_CATALOG,
  ASSET_PRESETS,
  ASSET_TYPE_ICONS,
  DEFAULT_ASSET_STYLE,
  assetCategoryById,
  assetPrompt,
  assetTypeById,
  badgesForType,
  firstTypeOf,
  presetById,
  presetOfType,
  type AssetCategory,
  type AssetCategoryId,
  type AssetPreset,
  type AssetType,
} from "./asset-catalog";
import { library, refreshLibrary } from "./library";
import { selectedProject as currentProject, settings, snapshot, t } from "./store";
import type { IconName } from "./icons";

export {
  ASSET_CATALOG,
  ASSET_PRESETS,
  ASSET_TYPE_ICONS,
  DEFAULT_ASSET_STYLE,
  assetCategoryById,
  assetPrompt,
  assetTypeById,
  badgesForType,
  firstTypeOf,
  presetById,
  presetOfType,
  type AssetCategory,
  type AssetCategoryId,
  type AssetPreset,
  type AssetType,
};

/**
 * The Generate panel's job, as the views see it. ComfyUI is called by the app (`ada-app::media`),
 * never from here. The names carry no `ada.` prefix, so `nsh.json` declares `generate.*` next to
 * `ada.*` and `terminal.*`.
 *
 *   views → app   generate.start     { jobId, projectId, prompt, workflow }
 *                 generate.speech    { jobId, projectId, text }
 *                 generate.workflows {} → generate.workflows { engine, workflows }
 *                 generate.cancel    { jobId }
 *   app → views   generate.queued    { jobId, promptId }
 *                 generate.progress  { jobId, promptId, elapsedMs, state?, queuePosition? }
 *                 generate.done      { jobId, promptId, path, bytes, width, height }
 *                 generate.speech    { jobId, path, bytes, asset } | { jobId, code, message, url? }
 *                 generate.error     { jobId, code, message, terminal, url?, node? }
 *                 generate.cancelled { jobId }
 *
 * A job ends with exactly one of `done`, an `error` with `terminal: true`, or `cancelled`. An
 * `error` with `terminal: false` is only `cancel-failed`: the job keeps going and the panel says so.
 * There is no percentage anywhere: ComfyUI gives none, so none is shown. The Audio category speaks
 * with Piper (`generate.speech`, one call, no queue) instead of running a workflow.
 */

/** The longest prompt the app accepts, in characters (`media::MAX_PROMPT_CHARS`). */
export const MAX_PROMPT_CHARS = 4_000;
/** How long the app waits for the image before `timeout` (`media::TIMEOUT`). */
export const TIMEOUT_MINUTES = 10;

/** What the panel shows: nothing yet, a job in flight, an image, a failure, a cancelled job. */
export type Phase = "empty" | "generating" | "done" | "error" | "cancelled";
/**
 * Where a job in flight is: `sending` (the app has not yet heard from ComfyUI), `accepted`
 * (ComfyUI took it; `/queue` has not said more) and ComfyUI's own `queued` and `running`.
 */
export type Stage = "sending" | "accepted" | "queued" | "running";

export interface Saved {
  promptId: string;
  assetId?: string;
  path: string;
  bytes: number;
  width: number;
  height: number;
  /** The library entry's own name and kind, when the reply carried them (speech is `audio`). */
  name?: string;
  kind?: string;
}

/** Why a job did not produce an image, as the app gave it: stable code, readable cause, URL and node when known. */
export interface Failure {
  code: string;
  message: string;
  url: string | null;
  node: string | null;
}

/** How many recent results the panel keeps and draws, as the legacy studio's `slice(0, 6)`. */
export const RECENT_MAX = 6;

/**
 * The legacy studio's nine categories with the number of asset types each holds (`ASSET_CATALOG`).
 * Image categories share the last chosen image workflow; Motion uses video.
 */
export const CATEGORIES: readonly { id: string; icon: IconName; key: string; types: number }[] = [
  { id: "ui", icon: "LayoutTemplate", key: "asset.category.ui", types: 9 },
  { id: "characters", icon: "UserRound", key: "asset.category.characters", types: 4 },
  { id: "objects", icon: "Box", key: "asset.category.objects", types: 2 },
  { id: "3d", icon: "Box", key: "asset.category.3d", types: 1 },
  { id: "environment", icon: "Mountain", key: "asset.category.environment", types: 2 },
  { id: "effects", icon: "Sparkles", key: "asset.category.effects", types: 1 },
  { id: "edit", icon: "PenTool", key: "asset.category.edit", types: 2 },
  { id: "motion", icon: "Clapperboard", key: "asset.category.motion", types: 2 },
  { id: "audio", icon: "Mic", key: "asset.category.audio", types: 2 },
];

export const phase = signal<Phase>("empty");
export interface Workflow {
  id: string;
  label: string;
  category?: string;
  available: boolean;
  missing: string[];
  needsImage?: boolean;
}
export const selectedWorkflow = signal("raw-1024");
export const selectedCategory = signal("ui");
export const selectedTypeId = signal<string | null>(null);
export const pendingGeneratorType = signal<string | null>(null);
export const sourceAssetId = signal("");
export const projectStyle = signal(DEFAULT_ASSET_STYLE);
export const styleLoading = signal(false);
export const styleSaving = signal(false);
export const seed = signal("");
export const countChoice = signal<"1" | "2" | "4">("1");
export const promptOverride = signal("");
export const parentId = signal("");
export const tileCheck = signal(false);
export const batchProgress = signal("");
const IMAGE_WORKFLOWS = ["raw-1024", "zimage-1024"];
let lastImageWorkflow = "raw-1024";
let lastMotionWorkflow = "wan-t2v";

export const workflowEngine = signal("loading");
// The catalog stays empty until the host answers `generate.workflows`; no labels are invented here.
export const workflows = signal<Workflow[]>([]);

export const activeType = (): AssetType | null =>
  selectedTypeId() === null ? null : (assetTypeById(selectedTypeId()!) ?? null);
export const activePreset = (): AssetPreset | undefined => presetOfType(activeType());

export const selectedWorkflowEntry = computed(
  () => workflows().find((item) => item.id === selectedWorkflow()) ?? null,
);
export const workflowNeedsSource = (): boolean =>
  selectedCategory() !== "audio" &&
  (activeType()?.needsSource === true || selectedWorkflowEntry()?.needsImage === true);
export const projectImages = computed(() =>
  library().projectId === currentProject()?.id ? library().assets.filter((asset) => asset.kind === "image") : [],
);

function isVideoWorkflow(w: Workflow): boolean {
  return w.id === "wan-t2v" || w.category === "video" || w.category === "motion";
}

function isAudioWorkflow(w: Workflow): boolean {
  return w.id === "acestep-audio" || w.category === "audio";
}

function isModelWorkflow(w: Workflow): boolean {
  return w.id === "hunyuan3d-glb" || w.category === "model" || w.category === "3d";
}

function isEditWorkflow(w: Workflow): boolean {
  return w.id === "qwen-edit-2511" || w.category === "edit" || w.needsImage === true;
}

function isImageWorkflow(w: Workflow): boolean {
  return !isVideoWorkflow(w) && !isAudioWorkflow(w) && !isModelWorkflow(w) && !isEditWorkflow(w) && (!w.category || w.category === "images");
}

function matchesCategoryWorkflow(w: Workflow, category: string): boolean {
  if (category === "motion" || category === "video") return isVideoWorkflow(w);
  if (category === "audio") return isAudioWorkflow(w);
  if (category === "3d" || category === "model") return isModelWorkflow(w);
  if (category === "edit") return isEditWorkflow(w);
  return isImageWorkflow(w);
}

function pickPreferredWorkflow(candidates: Workflow[], preferredId?: string): Workflow | undefined {
  if (preferredId) {
    const exactAvailable = candidates.find((w) => w.id === preferredId && w.available);
    if (exactAvailable) return exactAvailable;
  }
  const firstAvailable = candidates.find((w) => w.available);
  if (firstAvailable) return firstAvailable;
  if (preferredId) {
    const exactFallback = candidates.find((w) => w.id === preferredId);
    if (exactFallback) return exactFallback;
  }
  return candidates[0];
}

function resolveWorkflowForType(type: AssetType): string {
  const desired = presetOfType(type)?.workflow ?? type.workflow ?? "";
  const list = workflows();
  if (type.kind === "video") {
    const candidates = list.filter(isVideoWorkflow);
    const preferred = desired !== "" && candidates.some((w) => w.id === desired) ? desired : "wan-t2v";
    return pickPreferredWorkflow(candidates, preferred)?.id ?? lastMotionWorkflow;
  }
  if (type.kind === "audio") {
    const candidates = list.filter(isAudioWorkflow);
    const preferred = desired !== "" && candidates.some((w) => w.id === desired) ? desired : "acestep-audio";
    return pickPreferredWorkflow(candidates, preferred)?.id ?? (desired || "acestep-audio");
  }
  if (type.kind === "model") {
    const candidates = list.filter(isModelWorkflow);
    const preferred = desired !== "" && candidates.some((w) => w.id === desired) ? desired : "hunyuan3d-glb";
    return pickPreferredWorkflow(candidates, preferred)?.id ?? (desired || "hunyuan3d-glb");
  }
  if (type.needsSource) {
    const candidates = list.filter(isEditWorkflow);
    const preferred = desired !== "" && candidates.some((w) => w.id === desired) ? desired : "qwen-edit-2511";
    return pickPreferredWorkflow(candidates, preferred)?.id ?? lastImageWorkflow;
  }
  const candidates = list.filter(isImageWorkflow);
  const preferred =
    desired === "comfy-zimage-1024" || desired === "comfy-zimage-redmond-icon"
      ? "zimage-1024"
      : desired !== "" && candidates.some((w) => w.id === desired)
        ? desired
        : "raw-1024";
  return pickPreferredWorkflow(candidates, preferred)?.id ?? lastImageWorkflow;
}

export const studioOpen = signal(false);
export const studioTab = signal<"create" | "uikit">("create");
const studioCloseListeners: (() => void)[] = [];

export function onStudioClose(listener: () => void): void {
  studioCloseListeners.push(listener);
}

export function openStudioCreate(categoryOrType?: string): void {
  if (categoryOrType !== undefined && categoryOrType !== "") {
    if (assetTypeById(categoryOrType) !== undefined) {
      chooseCatalogType(categoryOrType);
    } else {
      selectCategory(categoryOrType);
    }
  }
  studioTab.set("create");
  studioOpen.set(true);
}

export function closeStudio(): void {
  studioOpen.set(false);
  for (const listener of studioCloseListeners) listener();
}

export function openGeneratorForType(typeId: string): void {
  chooseCatalogType(typeId);
  studioTab.set("create");
  studioOpen.set(true);
}

export function chooseCatalogType(id: string): void {
  if (phase() === "generating") return;
  const next = assetTypeById(id);
  if (!next) return;
  if (phase() !== "empty") {
    clearJob();
    phase.set("empty");
  }
  selectedTypeId.set(next.id);
  selectedCategory.set(next.category);
  if (next.id !== "speech") {
    selectedWorkflow.set(resolveWorkflowForType(next));
  }
  parentId.set("");
  promptOverride.set("");
  tileCheck.set(false);
  if (next.needsSource && sourceAssetId() === "" && projectImages()[0]) {
    sourceAssetId.set(projectImages()[0]!.id);
  }
}

export function chooseCatalogCategory(id: AssetCategoryId): void {
  if (phase() === "generating") return;
  chooseCatalogType(firstTypeOf(id).id);
}

let styleReqSerial = 0;
let styleProjectLoaded: string | null = null;

export function loadProjectStyle(projectId: string): void {
  if (!projectId) return;
  styleLoading.set(true);
  styleReqSerial += 1;
  try {
    host.post("media.style.get", { requestId: `style-get-${styleReqSerial}`, projectId });
  } catch {
    styleLoading.set(false);
  }
}

export function saveProjectStyle(projectId: string, nextStyle: string): void {
  if (!projectId) return;
  const clean = nextStyle.trim();
  projectStyle.set(clean);
  styleSaving.set(true);
  styleReqSerial += 1;
  try {
    host.post("media.style.save", { requestId: `style-save-${styleReqSerial}`, projectId, style: clean });
  } catch {
    styleSaving.set(false);
  }
}

export function categoryReason(id: string): string | null {
  const entry = selectedWorkflowEntry();
  if (id === "3d") {
    return entry?.category === "model" || entry?.category === "3d" ? null : "generateCategoryNeedsInput";
  }
  if (id === "edit") {
    return entry?.category === "edit" ? null : "generateCategoryNeedsInput";
  }
  return CATEGORIES.some((category) => category.id === id) ? null : "generateCategoryNoWorkflow";
}

/** Piper speaks (`speech`) while ComfyUI `acestep-audio` runs a workflow in the Audio category. */
export const isSpeech = (): boolean => selectedCategory() === "audio" && selectedTypeId() !== "music-acestep" && selectedWorkflowEntry()?.category !== "audio";
export function selectCategory(id: string): void {
  if (phase() === "generating") return;
  // Another category is another job: an image left on screen is not the audio that changed to,
  // as the legacy studio clears its result when the type changes (`AssetGenerator.tsx:172-193`).
  if (id !== selectedCategory() && phase() !== "empty") {
    clearJob();
    phase.set("empty");
  }
  selectedCategory.set(id);
  selectedTypeId.set(null);
  if (id === "motion") {
    selectedWorkflow.set(lastMotionWorkflow);
    return;
  }
  if (id === "audio") {
    const match = workflows().find((item) => item.id === "acestep-audio" || item.category === "audio");
    if (match) selectedWorkflow.set(match.id);
    return;
  }
  if (id === "3d") {
    const match = workflows().find((item) => item.id === "hunyuan3d-glb" || item.category === "model" || item.category === "3d");
    selectedWorkflow.set(match?.id ?? lastImageWorkflow);
    return;
  }
  if (id === "edit") {
    const match = workflows().find((item) => item.category === "edit");
    selectedWorkflow.set(match?.id ?? lastImageWorkflow);
    return;
  }
  selectedWorkflow.set(lastImageWorkflow);
}
export function selectWorkflow(id: string): void {
  if (phase() === "generating") return;
  const entry = workflows().find((item) => item.id === id);
  if (id === "wan-t2v" || entry?.category === "video" || entry?.category === "motion") {
    lastMotionWorkflow = id;
    selectedCategory.set("motion");
    selectedWorkflow.set(id);
    return;
  }
  if (entry?.category === "audio") {
    selectedCategory.set("audio");
    selectedTypeId.set("music-acestep");
    selectedWorkflow.set(id);
    return;
  }
  if (entry?.category === "model" || entry?.category === "3d") {
    selectedCategory.set("3d");
    selectedWorkflow.set(id);
    return;
  }
  if (entry?.category === "edit") {
    selectedCategory.set("edit");
    selectedWorkflow.set(id);
    return;
  }
  if (entry !== undefined || IMAGE_WORKFLOWS.includes(id)) {
    lastImageWorkflow = id;
    if (selectedCategory() === "motion" || selectedCategory() === "3d" || selectedCategory() === "edit" || selectedCategory() === "audio") {
      selectedCategory.set("ui");
    }
    selectedWorkflow.set(id);
  }
}
export const workflowStartsOnDemand = (): boolean =>
  workflowEngine() === "offline" && snapshot().engineLifecycle?.comfyui.canStart === true;
export function workflowReason(): string | null {
  if (workflowStartsOnDemand()) return null;
  if (workflowEngine() === "loading") return t("generateWorkflowLoading");
  if (workflowEngine() === "disabled") return t("generateWorkflowDisabled");
  if (workflowEngine() !== "ok") return t("generateWorkflowOffline");
  const workflow = workflows().find((item) => item.id === selectedWorkflow());
  if (workflow?.available) return null;
  return `${t("builder.settings.unavailable")}: ${workflow?.missing.join(", ") || t("generateWorkflowUnknown")}`;
}
export function refreshWorkflows(): void {
  workflowEngine.set("loading");
  if (!send("workflows", {})) workflowEngine.set("offline");
}
export const stage = signal<Stage>("sending");
/** The prompt in the input. It stays across jobs, so a retry or a variation starts from it. */
export const draft = signal("");
/** Time ComfyUI has had the job, from the last `progress`; null until the first one. */
export const elapsedMs = signal<number | null>(null);
export const queuePosition = signal<number | null>(null);
export const promptId = signal<string | null>(null);
export const saved = signal<Saved | null>(null);
export const failure = signal<Failure | null>(null);
/** Cancel was sent and nothing has answered yet. */
export const cancelling = signal(false);
/** A `cancel-failed`: the job goes on, and this is shown beside it until it ends. */
export const cancelNotice = signal<Failure | null>(null);
/** Why the saved image could not be drawn (the file is saved either way). */
export const previewError = signal<string | null>(null);
/** The path of the recent tile whose detail is open. The list itself comes from the disk library. */
export const pickedRecent = signal<string | null>(null);
/** Recent paths whose picture did not load, with the reason, so the tile can say so. */
export const recentFailed = signal<Record<string, string>>({});

let jobId: string | null = null;
let counter = 0;

/** The id of the job the panel follows (null when none is in flight or shown). Test-facing. */
export const currentJob = (): string | null => jobId;

/** Which setting or project fact stops a job before anything is sent; null when none does. */
export function blocker(): string | null {
  const reason = categoryReason(selectedCategory());
  if (reason !== null) return reason;
  const project = currentProject();
  if (project === null) return "generateNoProject";
  if (project.folder === "") return "generateNoFolder";
  // Audio is Piper's: the legacy studio asks only that the engine be enabled
  // (`AssetGenerator.tsx:132`); the app probes it and reports the real reason.
  if (isSpeech()) {
    const piper = (settings().mediaEngines as { piper?: { enabled?: unknown; url?: unknown } } | undefined)?.piper;
    if (piper?.enabled !== true || typeof piper.url !== "string" || piper.url.trim() === "") return "asset.speechOff";
    return null;
  }
  const comfyui = (settings().mediaEngines as { comfyui?: { enabled?: unknown; url?: unknown } } | undefined)?.comfyui;
  if (comfyui?.enabled !== true) return "generateEngineOff";
  if (typeof comfyui.url !== "string" || comfyui.url.trim() === "") return "generateNoUrl";
  if (workflowNeedsSource() && sourceAssetId() === "") {
    return projectImages().length === 0 ? "media.noSource" : "media.pickSource";
  }
  return null;
}

/** The prompt as it will be sent: studio override, compiled preset contract, or trimmed draft. */
export const promptText = (): string => {
  const override = promptOverride().trim();
  if (override !== "") return override;
  const preset = activePreset();
  const clean = draft().trim();
  if (preset !== undefined && clean !== "") return assetPrompt(preset, clean, projectStyle());
  if (activeType()?.kind === "model" && clean === "" && sourceAssetId() !== "") {
    const refName = projectImages().find((img) => img.id === sourceAssetId())?.name ?? "the reference";
    return `3D mesh from ${refName}`;
  }
  return clean;
};

export const canGenerate = (): boolean =>
  phase() !== "generating" &&
  (promptText() !== "" || (activeType()?.kind === "model" && sourceAssetId() !== "")) &&
  blocker() === null &&
  (isSpeech() || workflowReason() === null);

function send(name: string, data: Record<string, unknown>): boolean {
  try {
    host.post(`generate.${name}`, data);
    return true;
  } catch {
    return false;
  }
}

interface BatchRun {
  projectId: string;
  prompt: string;
  workflow: string;
  sourceAssetId: string;
  presetId: string;
  parentId: string;
  setId: string;
  index: number;
  total: number;
  explicitSeed: string;
}

let activeBatch: BatchRun | null = null;

function clearJob(): void {
  elapsedMs.set(null);
  queuePosition.set(null);
  promptId.set(null);
  saved.set(null);
  failure.set(null);
  cancelling.set(false);
  cancelNotice.set(null);
  previewError.set(null);
  batchProgress.set("");
  activeBatch = null;
}

function fail(code: string, message: string, url: string | null = null, node: string | null = null): void {
  activeBatch = null;
  batchProgress.set("");
  failure.set({ code, message, url, node });
  cancelling.set(false);
  phase.set("error");
}

function dispatchBatchItem(batch: BatchRun): void {
  counter += 1;
  jobId = `gen-${Date.now().toString(36)}-${counter}`;
  stage.set("sending");
  phase.set("generating");
  batchProgress.set(batch.total > 1 ? `${batch.index}/${batch.total}` : "");
  const payload: Record<string, unknown> = {
    jobId,
    projectId: batch.projectId,
    prompt: batch.prompt,
    workflow: batch.workflow,
  };
  if (batch.sourceAssetId !== "") payload.sourceAssetId = batch.sourceAssetId;
  if (batch.explicitSeed !== "") payload.values = { prompt: batch.prompt, seed: batch.explicitSeed };
  if (batch.presetId !== "") payload.presetId = batch.presetId;
  if (batch.setId !== "") payload.setId = batch.setId;
  if (batch.parentId !== "") payload.parentId = batch.parentId;
  if (!send("start", payload)) {
    jobId = null;
    fail("no-host", t("generateNoHost"));
  }
}

/** Sends the prompt to the app. Nothing is sent without a project folder, an enabled engine and a prompt. */
export function generate(): void {
  if (!canGenerate()) return;
  const project = currentProject();
  if (project === null) return;
  clearJob();
  tileCheck.set(false);
  // Speech is one call (`generateSpeech`, `core.ts:1107`): no queue and no progress, so the
  // answers are the command's own event and its own error, not the ComfyUI job's.
  if (isSpeech()) {
    counter += 1;
    jobId = `gen-${Date.now().toString(36)}-${counter}`;
    stage.set("sending");
    phase.set("generating");
    if (!send("speech", { jobId, projectId: project.id, text: draft().trim() || promptText() })) {
      jobId = null;
      fail("no-host", t("generateNoHost"));
    }
    return;
  }
  const type = activeType();
  const isImageRun = type === null || type.kind === "image";
  const total = type !== null && isImageRun ? Math.max(1, Math.min(4, Number(countChoice()) || 1)) : 1;
  const setId = total > 1 ? `set-${Date.now().toString(36)}-${counter + 1}` : "";
  const batch: BatchRun = {
    projectId: project.id,
    prompt: promptText(),
    workflow: selectedWorkflow(),
    sourceAssetId: workflowNeedsSource() ? sourceAssetId() : "",
    presetId: type?.presetId ?? type?.id ?? "",
    parentId: parentId(),
    setId,
    index: 1,
    total,
    explicitSeed: seed().trim(),
  };
  activeBatch = batch;
  dispatchBatchItem(batch);
}

export function similarResult(): void {
  const s = saved();
  const preset = activePreset();
  if (!s?.assetId || !preset) return;
  parentId.set(s.assetId);
  draft.set("");
  promptOverride.set("");
  if (preset.needsSource) sourceAssetId.set(s.assetId);
  clearJob();
  phase.set("empty");
}

export function variationResult(): void {
  const s = saved();
  if (!s?.assetId) return;
  parentId.set(s.assetId);
  seed.set("");
  clearJob();
  phase.set("empty");
}

export function useSavedAsSource(): void {
  const s = saved();
  if (!s?.assetId) return;
  sourceAssetId.set(s.assetId);
  clearJob();
  phase.set("empty");
}

/** Asks the app to cancel. The state does not change until the app says `cancelled` (or fails to). */
export function cancel(): void {
  if (phase() !== "generating" || jobId === null || cancelling()) return;
  cancelNotice.set(null);
  cancelling.set(true);
  if (!send("cancel", { jobId })) {
    cancelling.set(false);
    cancelNotice.set({ code: "no-host", message: t("generateNoHost"), url: null, node: null });
  }
}

interface Event {
  jobId?: unknown;
}
interface Accepted extends Event {
  promptId?: unknown;
}
interface Progress extends Event {
  promptId?: unknown;
  elapsedMs?: unknown;
  state?: unknown;
  queuePosition?: unknown;
}
interface Done extends Event {
  promptId?: unknown;
  path?: unknown;
  bytes?: unknown;
  width?: unknown;
  height?: unknown;
  asset?: unknown;
}
interface SpeechReply extends Event {
  path?: unknown;
  bytes?: unknown;
  asset?: unknown;
  code?: unknown;
  message?: unknown;
  url?: unknown;
}
interface Errored extends Event {
  code?: unknown;
  message?: unknown;
  terminal?: unknown;
  url?: unknown;
  node?: unknown;
}

/** An event of another job than the one in flight is stale (a finished job's last words). */
function mine(event: Event | null | undefined): boolean {
  return phase() === "generating" && jobId !== null && event?.jobId === jobId;
}

const text = (value: unknown): string | null => (typeof value === "string" && value !== "" ? value : null);
const count = (value: unknown): number => (typeof value === "number" && Number.isFinite(value) ? value : 0);

/** The library entry a reply carries: its id, name and kind, when it is an object. */
function assetFields(value: unknown): { assetId?: string; name?: string; kind?: string } {
  const row = value !== null && typeof value === "object" ? (value as Record<string, unknown>) : {};
  return {
    ...(text(row.id) === null ? {} : { assetId: text(row.id) as string }),
    ...(text(row.name) === null ? {} : { name: text(row.name) as string }),
    ...(text(row.kind) === null ? {} : { kind: text(row.kind) as string }),
  };
}

/** Host events of the Generate panel. Call once from the root. */
export function connectGenerate(): void {
  effect(() => {
    const pid = currentProject()?.id ?? null;
    if (pid !== null && pid !== styleProjectLoaded) {
      styleProjectLoaded = pid;
      loadProjectStyle(pid);
    }
  });
  host.on<{ projectId?: unknown; style?: unknown; error?: unknown }>("media.style", (event) => {
    styleLoading.set(false);
    styleSaving.set(false);
    const pid = typeof event?.projectId === "string" ? event.projectId : "";
    if (pid !== "" && pid !== currentProject()?.id) return;
    if (typeof event?.style === "string") {
      projectStyle.set(event.style);
    } else if (
      event?.style !== null &&
      typeof event?.style === "object" &&
      typeof (event.style as { text?: unknown }).text === "string"
    ) {
      projectStyle.set((event.style as { text: string }).text);
    } else if (event?.style === null) {
      projectStyle.set("");
    }
  });
  host.on<{
    engine: string;
    workflows: Workflow[];
    mediaWorkflows?: { id?: unknown; name?: unknown; kind?: unknown; needsImage?: unknown }[];
  }>("generate.workflows", (event) => {
    if (!event || !Array.isArray(event.workflows)) return;
    const media = Array.isArray(event.mediaWorkflows) ? event.mediaWorkflows : [];
    const needsById = new Map<string, boolean>();
    const kindById = new Map<string, string>();
    for (const entry of media) {
      if (typeof entry?.id === "string") {
        if (entry.needsImage === true) needsById.set(entry.id, true);
        if (typeof entry.kind === "string" && entry.kind !== "") kindById.set(entry.id, entry.kind);
      }
    }
    const nextWorkflows: Workflow[] = event.workflows.map((w) => ({
      ...w,
      ...(needsById.has(w.id) ? { needsImage: true } : {}),
      ...(w.category === undefined && kindById.has(w.id) ? { category: kindById.get(w.id) } : {}),
    }));
    workflows.set(nextWorkflows);
    workflowEngine.set(event.engine);
    const current = nextWorkflows.find((w) => w.id === selectedWorkflow());
    if (!current || !current.available) {
      const best = nextWorkflows.find((w) => matchesCategoryWorkflow(w, selectedCategory()) && w.available);
      if (best) {
        selectedWorkflow.set(best.id);
        if (isImageWorkflow(best)) lastImageWorkflow = best.id;
        else if (isVideoWorkflow(best)) lastMotionWorkflow = best.id;
      }
    }
  });
  host.on<Accepted>("generate.queued", (event) => {
    if (!mine(event)) return;
    promptId.set(text(event?.promptId));
    if (stage() === "sending") stage.set("accepted");
  });
  host.on<Progress>("generate.progress", (event) => {
    if (!mine(event)) return;
    if (typeof event?.elapsedMs === "number") elapsedMs.set(event.elapsedMs);
    if (event?.state === "queued" || event?.state === "running") stage.set(event.state);
    else if (stage() === "sending") stage.set("accepted");
    // A position only comes while queued; anything else clears it, so a stale one is never shown.
    queuePosition.set(event?.state === "queued" && typeof event.queuePosition === "number" ? event.queuePosition : null);
  });
  host.on<Done>("generate.done", (event) => {
    if (!mine(event)) return;
    const path = text(event?.path);
    if (path === null) {
      fail("bad-event", t("generateNoPath"));
      return;
    }
    const result = {
      promptId: text(event?.promptId) ?? "",
      path,
      bytes: count(event?.bytes),
      width: count(event?.width),
      height: count(event?.height),
      ...assetFields(event?.asset),
    };
    saved.set(result);
    cancelling.set(false);
    cancelNotice.set(null);
    // Recent is the disk: the app just wrote the file, so the list is reread from `assets.library`
    // rather than kept in memory (an asset deleted on disk must not come back).
    refreshLibrary();
    if (activeBatch && activeBatch.index < activeBatch.total) {
      activeBatch = { ...activeBatch, index: activeBatch.index + 1 };
      dispatchBatchItem(activeBatch);
      return;
    }
    activeBatch = null;
    batchProgress.set("");
    phase.set("done");
  });
  // `generate.speech` is one call, so it answers under its own name: the WAV that is already a
  // library asset (`{ jobId, path, bytes, asset }`) or the reason it was not made.
  host.on<SpeechReply>("generate.speech", (event) => {
    if (!mine(event)) return;
    const path = text(event?.path);
    if (path === null) {
      fail(
        text(event?.code) ?? "unknown",
        text(event?.message) ?? t("generateNoPath"),
        text(event?.url),
      );
      return;
    }
    saved.set({
      promptId: "",
      path,
      bytes: count(event?.bytes),
      width: 0,
      height: 0,
      ...assetFields(event?.asset),
    });
    cancelling.set(false);
    cancelNotice.set(null);
    phase.set("done");
    refreshLibrary();
  });
  host.on<Errored>("generate.error", (event) => {
    if (!mine(event)) return;
    const code = text(event?.code) ?? "unknown";
    const message = text(event?.message) ?? t("generateUnknownError");
    if (event?.terminal === false) {
      // `cancel-failed`: the job is still running. Say so, keep the state, let the user try again.
      cancelling.set(false);
      cancelNotice.set({ code, message, url: text(event?.url), node: text(event?.node) });
      return;
    }
    fail(code, message, text(event?.url), text(event?.node));
  });
  host.on<Event>("generate.cancelled", (event) => {
    if (!mine(event)) return;
    activeBatch = null;
    batchProgress.set("");
    cancelling.set(false);
    cancelNotice.set(null);
    phase.set("cancelled");
  });
}
