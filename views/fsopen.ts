// The desktop bridge's open and reveal commands, and the reason when one fails. The shell answers
// `ada.fs.opened { action, ok, path, error? }`; the answer names no view, so the one that asked last
// owns the failure and shows it in its own error band.
import { host, signal } from "nsh";
import { t } from "./store";

export type FsArea = "projects" | "work" | "settings" | "browser" | "viewer" | "uikit" | "task";

/** What the shell could not open: the view that asked, the path it asked for and the reason. */
export const fsFailure = signal<{ area: FsArea; path: string; text: string } | null>(null);

let asked: { area: FsArea; path: string } | null = null;

function request(command: string, area: FsArea, path: string, projectId?: string): void {
  asked = { area, path };
  fsFailure.set(null);
  host.post(command, projectId === undefined ? { path } : { projectId, path });
}

/**
 * Opens `path` with the system's file manager (a folder) or default app (a file).
 * With `projectId`, `path` is relative to that project and the shell resolves it portably.
 */
export const openPath = (area: FsArea, path: string, projectId?: string): void =>
  request("ada.fs.openPath", area, path, projectId);

/** Shows `path` in the file manager; with `projectId`, `path` is relative to that project. */
export const revealPath = (area: FsArea, path: string, projectId?: string): void =>
  request("ada.fs.revealPath", area, path, projectId);

/** The failure a view shows: only its own, and for `path` when the view has one open at a time. */
export const failureFor = (area: FsArea, path?: string): string | null => {
  const failure = fsFailure();
  return failure !== null && failure.area === area && (path === undefined || failure.path === path) ? failure.text : null;
};

/** Listens for the shell's answer. Call once from the root. */
export function connectFsOpen(): void {
  host.on<{ action?: unknown; ok?: unknown; path?: unknown; error?: unknown }>("ada.fs.opened", (data) => {
    if (data?.ok !== false) {
      fsFailure.set(null);
      return;
    }
    if (asked === null) return;
    const reason = typeof data.error === "string" && data.error !== "" ? data.error : t("fsOpenUnknown");
    fsFailure.set({ ...asked, text: `${t("fsOpenFailed")}: ${reason}` });
  });
}
