// The build files a project keeps as media: the Builder's media tab adds them with the system
// dialog and the shell copies them under the project's media library.
//
//   views → app   ada.fs.pickFile       { title, multiple: true, filters }
//                 builder.media.import  { projectId, taskId?, paths }
//   app → views   ada.fs.picked         { action, ok, paths, files, cancelled, error? }
//                 builder.media         { projectId, imported } | { projectId, error }
//
// One dialog and one import per project at a time: the button waits for the answer, and a failure
// shows the shell's own words. The list itself is `assets.library` (see `library.ts`).
import { host, signal } from "nsh";
import { refreshLibrary } from "./library";
import { t } from "./store";

/** The extensions the legacy media dialog offered (`src/main/index.ts:92`). */
const FILTERS = [
  "png", "jpg", "jpeg", "webp", "gif", "avif", "bmp", "svg",
  "wav", "mp3", "ogg", "flac", "m4a", "opus",
  "mp4", "webm", "mkv", "mov",
  "glb", "gltf", "fbx", "obj",
  "ttf", "otf", "woff", "woff2",
  "zip", "tar", "gz",
];

/** The dialog this panel opened, and the project waiting for its answer. */
interface Picking {
  projectId: string;
  taskId: string | null;
}

const picking = signal<Picking | null>(null);
/** The projects with an import on its way. */
const pending = signal<Record<string, true>>({});
/** The shell's words for the last import of a project that brought no list. */
const failures = signal<Record<string, string>>({});

/** An import of this project has not been answered yet. */
export const mediaPending = (projectId: string): boolean => pending()[projectId] === true;
/** The shell's words for the last import of a project that failed, if any. */
export const mediaFailureOf = (projectId: string): string | undefined => failures()[projectId];
/** The media dialog is open for this panel; the add button waits for it. */
export const mediaPicking = (): boolean => picking() !== null;

function remember(projectId: string, failure: string | null): void {
  const next = { ...failures() };
  if (failure === null) delete next[projectId];
  else next[projectId] = failure;
  failures.set(next);
}

function flying(projectId: string, on: boolean): void {
  const next = { ...pending() };
  if (on) next[projectId] = true;
  else delete next[projectId];
  pending.set(next);
}

/** `ada.fs.pickFile`: the person chooses the files; nothing is imported until it answers. */
export function pickMediaFiles(projectId: string, taskId: string | null): void {
  if (projectId === "" || picking() !== null) return;
  remember(projectId, null);
  picking.set({ projectId, taskId });
  try {
    host.post("ada.fs.pickFile", { title: t("builder.media"), multiple: true, filters: FILTERS });
  } catch {
    picking.set(null);
    remember(projectId, t("builder.noReply"));
  }
}

/** `builder.media.import`: the shell validates, copies and records the sidecar on its own thread. */
function importFiles(projectId: string, taskId: string | null, paths: string[]): void {
  if (projectId === "" || pending()[projectId] === true) return;
  remember(projectId, null);
  flying(projectId, true);
  const body: Record<string, unknown> = { projectId, paths };
  if (taskId !== null && taskId !== "") body.taskId = taskId;
  try {
    host.post("builder.media.import", body);
  } catch {
    flying(projectId, false);
    remember(projectId, t("builder.noReply"));
  }
}

/** Listens for the dialog and the import answers. Call once from the root. */
export function connectBuilderMedia(): void {
  host.on<{ action?: unknown; paths?: unknown; cancelled?: unknown; error?: unknown }>("ada.fs.picked", (data) => {
    // Another picker's answer (chat attachments, a plugin's folder) is not this panel's.
    const asked = picking();
    if (asked === null || data?.action !== "ada.fs.pickFile") return;
    picking.set(null);
    if (data.cancelled === true) return;
    if (typeof data.error === "string" && data.error !== "") {
      remember(asked.projectId, data.error);
      return;
    }
    const paths = Array.isArray(data.paths)
      ? data.paths.filter((path): path is string => typeof path === "string" && path !== "")
      : [];
    if (paths.length > 0) importFiles(asked.projectId, asked.taskId, paths);
  });
  host.on<{ projectId?: unknown; imported?: unknown; error?: unknown }>("builder.media", (data) => {
    const projectId = typeof data?.projectId === "string" ? data.projectId : "";
    if (projectId === "") return;
    flying(projectId, false);
    const error = data.error as { message?: unknown } | null | undefined;
    if (error !== null && typeof error === "object") {
      const message = typeof error.message === "string" && error.message !== "" ? error.message : t("builder.noReply");
      remember(projectId, message);
      return;
    }
    if (!Array.isArray(data.imported)) return;
    remember(projectId, null);
    refreshLibrary();
  });
}
