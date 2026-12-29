import { computed, host, signal } from "nsh";
import { addMediaAssets, currentProject, type ComposerMedia } from "./chat";
import { library, refreshLibrary } from "./library";
import { go, settings, settingsSection, snapshot, t } from "./store";

/**
 * The generation tray anchored to the composer, from the legacy `components/chat/GenerationTray.tsx`:
 * a floating surface that draws one asset and adopts it into the message being written. Nothing is
 * sent from here: a finished asset becomes one more entry of the project's media library and is
 * attached to the draft, as the legacy does.
 *
 * Two sources draw, as the legacy offers each one only when its engine is on and answers:
 *
 *   views → app   generate.status {}
 *                 generate.workflows {}
 *                 generate.image  { jobId, projectId, workflow, values, name, sourceAssetId? }
 *                 generate.speech { jobId, projectId, text, voice }
 *                 media.url { projectId, assetId }
 *   app → views   each of those names carries its reply; `generate.done` ends an image job,
 *                 `generate.speech` answers the speech call and `generate.error` says why a job
 *                 did not finish.
 *
 * The voice is the one the field names; with it empty the host uses the saved
 * `mediaEngines.piper.model` and, failing that, the first voice Piper publishes (`pickVoice`).
 */

interface EngineStatus {
  ok?: unknown;
  error?: unknown;
}

interface StatusReply {
  comfyui?: EngineStatus;
  piper?: EngineStatus;
}

/** One entry of `generate.workflows.mediaWorkflows`, the legacy `MediaWorkflow` shape. */
export interface TrayWorkflow {
  id: string;
  name: string;
  kind: string;
  needsImage: boolean;
}

/** A finished picture, as the tray paints it and as "Add to message" carries it. */
export interface TrayResult {
  asset: ComposerMedia;
  url: string;
}

export const trayOpen = signal(false);
/** The source that draws: ComfyUI's workflows or Piper's speech. */
export type TraySource = "comfyui" | "piper";
export const traySource = signal<TraySource>("comfyui");
export const trayInstruction = signal("");
/** The voice Piper is asked for; empty falls back to the saved `mediaEngines.piper.model`. */
export const trayVoice = signal("");
export const trayWorkflow = signal("");
export const traySourceAsset = signal("");
export const trayBusy = signal(false);
export const trayError = signal("");
/** The asset the tray just made; its preview (an image or a video) arrives through `media.url`. */
export const trayMade = signal<TrayResult | null>(null);
export const trayStatus = signal<StatusReply | null>(null);
export const trayWorkflows = signal<TrayWorkflow[]>([]);

let jobId: string | null = null;
let counter = 0;

const text = (value: unknown): string => (typeof value === "string" ? value : "");

function post(name: string, data: Record<string, unknown>): boolean {
  try {
    host.post(name, data);
    return true;
  } catch {
    return false;
  }
}

export const trayProjectId = (): string => currentProject()?.id ?? "";

export const comfyReady = (): boolean =>
  trayStatus()?.comfyui?.ok === true || snapshot().engineLifecycle?.comfyui.canStart === true;

export const piperReady = (): boolean => {
  const piper = (settings().mediaEngines as { piper?: { enabled?: unknown } } | undefined)?.piper;
  return piper?.enabled === true && (trayStatus()?.piper?.ok === true || snapshot().engineLifecycle?.piper.canStart === true);
};

/** The saved voice, shown as the field's placeholder when the person did not type one. */
export const savedVoice = (): string => {
  const piper = (settings().mediaEngines as { piper?: { model?: unknown } } | undefined)?.piper;
  return typeof piper?.model === "string" ? piper.model : "";
};

/** The image workflows the catalogue offers, `mediaWorkflows` filtered as the legacy does. */
export const imageWorkflows = computed((): TrayWorkflow[] => trayWorkflows().filter((entry) => entry.kind === "image"));
export const selectedWorkflow = computed((): TrayWorkflow | null =>
  imageWorkflows().find((entry) => entry.id === trayWorkflow()) ?? null,
);
/** The chosen workflow draws from a picture the project already has (`Workflow.needsImage`). */
export const workflowNeedsSource = (): boolean => selectedWorkflow()?.needsImage === true;

/** The pictures the project already holds, from `assets.library` (`kind === "image"`). */
export const projectImages = computed(() => library().assets.filter((asset) => asset.kind === "image"));

const instruction = (): string => trayInstruction().trim();

/** The legacy's `canGenerate` (`GenerationTray.tsx:96-122`) for the source that draws. */
export const canGenerate = (): boolean => {
  if (trayBusy()) return false;
  if (traySource() === "piper") return piperReady() && instruction().length >= 1;
  return (
    comfyReady() &&
    trayWorkflow() !== "" &&
    instruction().length >= 3 &&
    (!workflowNeedsSource() || traySourceAsset() !== "")
  );
};

/** Reads everything the tray shows: the engines, the workflows and the library. */
export function refreshTray(): void {
  post("generate.status", {});
  post("generate.workflows", {});
  refreshLibrary();
}

export function openTray(): void {
  if (currentProject() === null) return;
  // The legacy tray is made on each opening, so it starts from the same form every time.
  traySource.set("comfyui");
  trayInstruction.set("");
  trayVoice.set(savedVoice());
  traySourceAsset.set("");
  trayError.set("");
  trayMade.set(null);
  trayOpen.set(true);
  refreshTray();
}

export function closeTray(): void {
  trayOpen.set(false);
  trayBusy.set(false);
}

/** "Again": the surface goes back to the form, keeping the instruction it was drawn from. */
export function again(): void {
  trayMade.set(null);
  trayError.set("");
}

/** A source that is not configured opens Settings → Assets, where its token or engine lives. */
export function openAssets(): void {
  closeTray();
  go("settings");
  settingsSection.set("assets");
}

function failed(message: string): void {
  trayBusy.set(false);
  trayError.set(message);
}

/** Sends the instruction to the source that draws; nothing is sent when it cannot. */
export function generateTray(): void {
  if (!canGenerate()) return;
  const project = currentProject();
  if (project === null) return;
  trayError.set("");
  trayMade.set(null);
  counter += 1;
  jobId = `tray-${Date.now().toString(36)}-${counter}`;
  trayBusy.set(true);
  // Piper is one call (`generateSpeech`, `core.ts:1107`): the text and the voice, no workflow.
  if (traySource() === "piper") {
    const sent = post("generate.speech", {
      jobId,
      projectId: project.id,
      text: instruction(),
      voice: trayVoice().trim(),
    });
    if (!sent) failed(t("generateNoHost"));
    return;
  }
  const name = `${instruction().slice(0, 40) || "image"}.png`;
  const sent = post("generate.image", {
    jobId,
    projectId: project.id,
    workflow: trayWorkflow(),
    values: { prompt: instruction(), seed: String(Math.floor(Math.random() * 1_000_000_000)) },
    name,
    ...(workflowNeedsSource() ? { sourceAssetId: traySourceAsset() } : {}),
  });
  if (!sent) failed(t("generateNoHost"));
}

/** "Add to message": the finished picture is already a library asset, so it joins the draft. */
export function attachTray(): void {
  const made = trayMade();
  if (made === null) return;
  addMediaAssets([made.asset]);
  closeTray();
}

/** One library entry out of a reply of the host; null when the reply did not carry one. */
function assetOf(value: Record<string, unknown>): ComposerMedia | null {
  const id = text(value.id);
  const path = text(value.path);
  if (id === "" || path === "") return null;
  return {
    id,
    path,
    name: text(value.name) || path.split("/").at(-1) || id,
    kind: text(value.kind) || "other",
    mime: text(value.mime) || "application/octet-stream",
    bytes: typeof value.bytes === "number" ? value.bytes : 0,
  };
}

/** A `generate.done`: the picture is already an asset, and its preview comes from `media.url`. */
function done(value: Record<string, unknown>): void {
  const raw = value.asset;
  const fields = raw !== null && typeof raw === "object" ? (raw as Record<string, unknown>) : null;
  // `generate.done` carries the file's path beside the asset; the asset names the library entry.
  const path = text(value.path);
  const asset =
    fields === null ? null : assetOf({ ...fields, path: text(fields.path) || path });
  if (asset === null) {
    failed(t("generateNoPath"));
    return;
  }
  trayBusy.set(false);
  trayMade.set({ asset, url: "" });
  // Only a picture or a video has something to show; a WAV joins the message as it is.
  if (asset.kind === "image" || asset.kind === "video") {
    post("media.url", { projectId: trayProjectId(), assetId: asset.id });
  }
}

/** Host events of the tray. Called once from the root, as the other `connect*` functions are. */
export function connectTray(): void {
  host.on<StatusReply>("generate.status", (data) => {
    if (data === null || typeof data !== "object") return;
    trayStatus.set(data);
  });
  host.on<{ mediaWorkflows?: unknown }>("generate.workflows", (data) => {
    if (data === null || !Array.isArray(data.mediaWorkflows)) return;
    const workflows: TrayWorkflow[] = [];
    for (const entry of data.mediaWorkflows) {
      if (entry === null || typeof entry !== "object") continue;
      const row = entry as Record<string, unknown>;
      const id = text(row.id);
      const name = text(row.name);
      if (id === "" || name === "") continue;
      workflows.push({ id, name, kind: text(row.kind), needsImage: row.needsImage === true });
    }
    trayWorkflows.set(workflows);
    const images = workflows.filter((entry) => entry.kind === "image");
    if (trayWorkflow() === "" || !images.some((entry) => entry.id === trayWorkflow())) {
      trayWorkflow.set(images[0]?.id ?? "");
    }
  });
  host.on<Record<string, unknown>>("generate.done", (data) => {
    if (data === null || data.jobId !== jobId) return;
    jobId = null;
    done(data);
  });
  // Piper's one call answers under its own name: the WAV that is already a library asset, or the
  // reason it was not made.
  host.on<Record<string, unknown>>("generate.speech", (data) => {
    if (data === null || data.jobId !== jobId) return;
    jobId = null;
    if (text(data.path) === "") {
      trayBusy.set(false);
      trayError.set(text(data.message) || t("generateUnknownError"));
      return;
    }
    // The legacy adopts the WAV into the message and closes the tray (`GenerationTray.tsx:141-146`).
    done(data);
    attachTray();
  });
  host.on<Record<string, unknown>>("generate.error", (data) => {
    if (data === null || data.jobId !== jobId) return;
    if (data.terminal === false) return;
    jobId = null;
    failed(text(data.message) || t("generateUnknownError"));
  });
  host.on<{ ok?: unknown; id?: unknown; url?: unknown }>("media.url", (data) => {
    if (data === null || data.ok === false) return;
    if (typeof data.id !== "string" || typeof data.url !== "string") return;
    const made = trayMade();
    if (made === null || made.asset.id !== data.id) return;
    trayMade.set({ asset: made.asset, url: data.url });
  });
}
