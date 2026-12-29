import { Clipboard, effect, host, signal, untracked } from "nsh";
import { library, type LibraryAsset } from "./library";
import { selectedProject as currentProject, t } from "./store";

/**
 * Whisper transcription of one audio asset of the open project's library (`generate.transcribe`).
 *
 *   views → app   generate.transcribe { jobId, projectId, assetId }
 *   app → views   generate.transcribe { jobId, assetId, text }
 *                 generate.transcribe { jobId, assetId, code, message, url? }
 *
 * One request and one answer, under the command's own event name (`media/mod.rs`): there is no
 * queue or progress. A late answer of another job is ignored; an error keeps the shell message.
 */
export type TranscribePhase = "idle" | "waiting" | "done" | "error";

export interface TranscribeFailure {
  code: string;
  message: string;
  url: string | null;
}

export const transcribeAssetId = signal("");
export const transcribePhase = signal<TranscribePhase>("idle");
export const transcribeText = signal<string | null>(null);
export const transcribeFailure = signal<TranscribeFailure | null>(null);
export const transcribeCopied = signal(false);

let jobId: string | null = null;
let counter = 0;

/** The audio assets of the open project's library, the only ones Whisper accepts. */
export function transcribeAudios(): LibraryAsset[] {
  const projectId = currentProject()?.id ?? null;
  const lib = library();
  return projectId !== null && lib.projectId === projectId
    ? lib.assets.filter((asset) => asset.kind === "audio")
    : [];
}

export function chooseTranscribeAsset(assetId: string): void {
  if (transcribePhase() === "waiting") return;
  transcribeAssetId.set(assetId);
  transcribeText.set(null);
  transcribeFailure.set(null);
  transcribeCopied.set(false);
  transcribePhase.set("idle");
}

function resetTranscribe(): void {
  // A project or library change invalidates any job in flight: its late answer finds no job.
  jobId = null;
  transcribeText.set(null);
  transcribeFailure.set(null);
  transcribeCopied.set(false);
  transcribePhase.set("idle");
}

export function clearTranscribe(): void {
  if (transcribePhase() === "waiting") return;
  transcribeAssetId.set("");
  resetTranscribe();
}

/** Sends one audio asset of the open project to the configured Whisper engine. */
export function transcribe(assetId = transcribeAssetId()): void {
  if (transcribePhase() === "waiting") return;
  const project = currentProject();
  const id = assetId.trim();
  if (project === null || id === "") return;
  const nextJob = `tr-${Date.now().toString(36)}-${++counter}`;
  jobId = nextJob;
  transcribeText.set(null);
  transcribeFailure.set(null);
  transcribeCopied.set(false);
  transcribePhase.set("waiting");
  try {
    host.post("generate.transcribe", { jobId: nextJob, projectId: project.id, assetId: id });
  } catch {
    jobId = null;
    transcribeFailure.set({ code: "no-host", message: t("generateNoHost"), url: null });
    transcribePhase.set("error");
  }
}

/** Puts the returned transcript on the clipboard. */
export async function copyTranscript(): Promise<void> {
  const text = transcribeText();
  if (text === null) return;
  try {
    const result = await Clipboard.writeText(text);
    if (result !== "failed") transcribeCopied.set(true);
  } catch {
    // The clipboard refused it; the text stays selectable on screen.
  }
}

const text = (value: unknown): string | null =>
  typeof value === "string" && value !== "" ? value : null;

/** Host events of the transcription action. Call once from the root. */
export function connectTranscribe(): void {
  host.on<{ jobId?: unknown; assetId?: unknown; text?: unknown; code?: unknown; message?: unknown; url?: unknown }>(
    "generate.transcribe",
    (event) => {
      const id = typeof event?.jobId === "string" ? event.jobId : "";
      if (jobId === null || id !== jobId) return;
      jobId = null;
      const result = typeof event?.text === "string" ? event.text : null;
      const code = text(event?.code);
      if (result !== null && code === null) {
        transcribeText.set(result);
        transcribeFailure.set(null);
        transcribePhase.set("done");
        return;
      }
      transcribeFailure.set({
        code: code ?? "unknown",
        message: text(event?.message) ?? t("generateUnknownError"),
        url: text(event?.url),
      });
      transcribePhase.set("error");
    },
  );

  // A project or library change discards the shown result and any job still in flight.
  let lastProject: string | null | undefined = undefined;
  let lastLibrary: unknown = undefined;
  effect(() => {
    const project = currentProject()?.id ?? null;
    const lib = library();
    if (lastProject === undefined && lastLibrary === undefined) {
      lastProject = project;
      lastLibrary = lib;
      return;
    }
    if (project === lastProject && lib === lastLibrary) return;
    lastProject = project;
    lastLibrary = lib;
    untracked(resetTranscribe);
  });
}
