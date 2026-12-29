// The shell's answer to `ada.settings.export` (`ada.settings.exported`): the save dialog and file
// write belong to the shell; the view only asks and shows the literal reason on failure. Cancelling
// and a successful save say nothing and never mark the settings as Saved.
import { host, signal } from "nsh";
import { t } from "./store";

export interface SettingsExportReply {
  ok: boolean;
  cancelled: boolean;
  path: string | null;
  error: string | null;
}

/** The last answer the shell sent, or `null` before one arrives or after a retry cleared it. */
export const settingsExport = signal<SettingsExportReply | null>(null);

/** Clears the previous answer so a retry waits for the shell's new one. */
export function clearSettingsExport(): void {
  settingsExport.set(null);
}

/** The literal reason shown in `data-file-error`, only when the shell answered `ok:false`. */
export function settingsExportError(): string | null {
  const reply = settingsExport();
  if (reply === null || reply.ok) return null;
  return reply.error !== null && reply.error !== "" ? reply.error : t("fsOpenUnknown");
}

/** Listens for the shell's answer. Call once from the root. */
export function connectSettingsExport(): void {
  host.on<{ action?: unknown; ok?: unknown; cancelled?: unknown; path?: unknown; error?: unknown }>(
    "ada.settings.exported",
    (data) => {
      if (data === null || typeof data !== "object") return;
      const ok = data.ok === true;
      const cancelled = data.cancelled === true;
      const path = typeof data.path === "string" ? data.path : null;
      const error = typeof data.error === "string" && data.error !== "" ? data.error : null;
      settingsExport.set({ ok, cancelled, path, error });
    },
  );
}
