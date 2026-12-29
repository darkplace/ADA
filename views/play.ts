// Play on a project (change `builder-play`). The view posts `builder.play { projectId }`; the shell
// answers by the event `builder.play { projectId, ok, family, url?, error? }`. With a `url` the result
// opens in the Browser panel; with none it is running on its own; with `ok: false` the reason goes to
// the project's band. One Play is in flight at a time: the shell refuses a second one.
import { host, signal } from "nsh";
import { openBrowserUrl } from "./screens/panels/Browser";
import { t } from "./store";

/** What the last answer for a project said: it is running with no address, or it failed with a reason. */
export type PlayResult = { projectId: string; kind: "running" | "error"; text: string };

/** The project whose Play is on its way (the button is disabled while there is one). */
export const playing = signal<string | null>(null);
/** The last answer, one per project: the page shows it only on the project it names. */
export const playResult = signal<PlayResult | null>(null);

/** Asks the shell to play `projectId`. Ignored while another Play is in flight. */
export function playProject(projectId: string): void {
  if (playing() !== null || projectId === "") return;
  playResult.set(null);
  playing.set(projectId);
  try {
    host.post("builder.play", { projectId });
  } catch {
    playing.set(null);
    playResult.set({ projectId, kind: "error", text: `${t("playFailed")}: ${t("playNoHost")}` });
  }
}

/** The answer a project's page shows: only the one that names it. */
export const playResultFor = (projectId: string): PlayResult | null => {
  const result = playResult();
  return result !== null && result.projectId === projectId ? result : null;
};

const failed = (projectId: string, reason: string): PlayResult => ({ projectId, kind: "error", text: `${t("playFailed")}: ${reason}` });

/** Listens for the shell's answer. Call once from the root. */
export function connectPlay(): void {
  host.on<{ projectId?: unknown; ok?: unknown; family?: unknown; url?: unknown; error?: unknown }>("builder.play", (data) => {
    const projectId = typeof data?.projectId === "string" ? data.projectId : "";
    if (projectId === "") return;
    if (playing() === projectId) playing.set(null);
    if (data.ok !== true) {
      const reason = typeof data.error === "string" && data.error !== "" ? data.error : t("playUnknown");
      playResult.set(failed(projectId, reason));
      return;
    }
    if (typeof data.url === "string" && data.url !== "") {
      // Only a web address opens: anything else is declared instead of loaded.
      playResult.set(openBrowserUrl(data.url) ? null : failed(projectId, t("playBadUrl")));
      return;
    }
    playResult.set({ projectId, kind: "running", text: t("playRunning") });
  });
}
