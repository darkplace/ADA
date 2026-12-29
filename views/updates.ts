// About > Updates and the sidebar update indicator, backed by NSH's native updater (`nsh/updater`).
//
// `connectUpdates` starts a quiet check when the app connects and repeats it every six hours;
// quiet checks never show an error state. A manual check from About reports every outcome.
// When a newer release is found the sidebar signal `updateAvailable` turns on and, when the
// installed app can replace itself (`canInstall`), the archive downloads in the background with
// progress, NSH verifies its SHA-256 against the manifest, and `installOnQuit` stages it so the
// next launch runs the new version. About offers Install and restart (`installAndRestart`) and
// Open release. When the app cannot replace itself, nothing is downloaded and About shows the
// release page.
//
// The state is one state machine: idle -> checking -> latest | available -> downloading -> ready
// -> installing, with an error state that keeps the update it belongs to so Retry is available
// after a download or install failure.
import { host, openUrl, signal } from "nsh";
import { checkForUpdate, downloadUpdate, installAndRestart, installOnQuit, shellInfo, type AppUpdate, type UpdateProgress } from "nsh/updater";
import { lang, snapshot, updateAvailable } from "./store";

/** Which step failed, so the UI can name the failure when the shell gives no reason. */
export type UpdatePhase = "check" | "download" | "install";

/** What About knows about the last check, download and install. */
export type UpdateState =
  | { kind: "idle" }
  | { kind: "checking" }
  | { kind: "latest"; version: string }
  | { kind: "available"; update: AppUpdate }
  | { kind: "downloading"; update: AppUpdate; received: number; total: number | null }
  /** Downloaded and verified by NSH; install on quit is being staged. */
  | { kind: "ready"; update: AppUpdate }
  /** Install requested: `restart` true while `installAndRestart` runs, false once `installOnQuit` waits. */
  | { kind: "installing"; update: AppUpdate; restart: boolean }
  | { kind: "error"; reason: string; update: AppUpdate | null; phase: UpdatePhase };

const SIX_HOURS_MS = 6 * 60 * 60 * 1000;
const SEMVER = /^v?\d+\.\d+(?:\.\d+)?(?:[-+][0-9A-Za-z.-]+)?$/;

const state = signal<UpdateState>({ kind: "idle" });

/** The last state, as About draws it. */
export const updateState = (): UpdateState => state();

/** A manual check is on its way; Check now wears the spinner and cannot be pressed again. */
export const updateChecking = (): boolean => state().kind === "checking";

/** The update this state belongs to, when it has one. */
export function updateTarget(now: UpdateState = state()): AppUpdate | null {
  switch (now.kind) {
    case "available":
    case "downloading":
    case "ready":
    case "installing":
      return now.update;
    case "error":
      return now.update;
    default:
      return null;
  }
}

/** The version About shows as installed: the packaged shell version, else the snapshot's build. */
export function installedVersion(): string {
  try {
    const version = (shellInfo().version ?? "").trim();
    if (version !== "") return /^[vV]/.test(version) ? version : `v${version}`;
  } catch {
    // A runtime without the updater falls back to the snapshot below.
  }
  const app = snapshot().appVersion?.trim() ?? "";
  if (app !== "") return /^[vV]/.test(app) ? app : `v${app}`;
  const tag = snapshot().buildTag?.trim() ?? "";
  if (tag === "" || !SEMVER.test(tag)) return "—";
  return /^[vV]/.test(tag) ? tag : `v${tag}`;
}

function errorText(error: unknown): string {
  if (error instanceof Error && error.message.trim() !== "") return error.message.trim();
  if (typeof error === "string") return error.trim();
  const code = (error as { code?: unknown } | null)?.code;
  return typeof code === "string" ? code : "";
}

let connected = false;
let checkSeq = 0;
let manualInFlight = false;
let downloadSeq = 0;
let downloadBusy = false;

/**
 * One check. A manual check (`quiet` false) shows "checking" and reports its outcome; a quiet
 * check leaves the current state as it is until an update is found and swallows every failure.
 * Only the newest check may settle, so a stale reply never overwrites a later one.
 */
async function runCheck(quiet: boolean): Promise<void> {
  if (!quiet && manualInFlight) return;
  if (!quiet) manualInFlight = true;
  const seq = ++checkSeq;
  if (!quiet) state.set({ kind: "checking" });
  try {
    const found = await checkForUpdate({ locale: lang() });
    if (seq !== checkSeq) return;
    if (found === null) {
      updateAvailable.set(false);
      state.set({ kind: "latest", version: installedVersion() });
      return;
    }
    updateAvailable.set(true);
    state.set({ kind: "available", update: found });
    if (found.canInstall) void startDownload(found);
  } catch (error) {
    if (seq !== checkSeq) return;
    if (quiet) return;
    state.set({ kind: "error", reason: errorText(error), update: null, phase: "check" });
  } finally {
    if (!quiet) manualInFlight = false;
  }
}

/**
 * Downloads the update the last check found and stages it for install on quit. Progress updates
 * the downloading state; NSH verifies the archive before `downloadUpdate` resolves, then
 * `installOnQuit` unpacks and checks it and leaves it waiting for the next quit. A failure keeps
 * the update so Retry can run this again.
 */
function startDownload(update: AppUpdate): void {
  if (!update.canInstall || downloadBusy) return;
  downloadBusy = true;
  const seq = ++downloadSeq;
  state.set({ kind: "downloading", update, received: 0, total: null });
  void (async () => {
    try {
      await downloadUpdate((progress: UpdateProgress) => {
        if (seq !== downloadSeq) return;
        const current = state();
        if (current.kind !== "downloading") return;
        state.set({
          kind: "downloading",
          update,
          received: progress.received,
          total: typeof progress.total === "number" ? progress.total : null,
        });
      });
      if (seq !== downloadSeq) return;
      state.set({ kind: "ready", update });
      try {
        await installOnQuit();
        if (seq !== downloadSeq) return;
        state.set({ kind: "installing", update, restart: false });
      } catch (error) {
        if (seq !== downloadSeq) return;
        state.set({ kind: "error", reason: errorText(error), update, phase: "install" });
      }
    } catch (error) {
      if (seq !== downloadSeq) return;
      state.set({ kind: "error", reason: errorText(error), update, phase: "download" });
    } finally {
      if (seq === downloadSeq) downloadBusy = false;
    }
  })();
}

/** Asks for one manual check; a check already in flight is not doubled. */
export function checkForUpdates(): void {
  const kind = state().kind;
  if (manualInFlight || kind === "downloading" || kind === "ready" || kind === "installing") return;
  void runCheck(false);
}

/** Retries a failed download or install of the update the error belongs to. */
export function retryUpdate(): void {
  const now = state();
  if (now.kind !== "error" || now.update === null || !now.update.canInstall) return;
  downloadBusy = false;
  startDownload(now.update);
}

/** Replaces the installed app now and restarts; the promise settles only on failure. */
export function installAndRestartUpdate(): void {
  const now = state();
  if (now.kind !== "ready" && now.kind !== "installing") return;
  if (!now.update.canInstall) return;
  if (now.kind === "installing" && now.restart) return;
  const update = now.update;
  state.set({ kind: "installing", update, restart: true });
  void (async () => {
    try {
      await installAndRestart();
    } catch (error) {
      state.set({ kind: "error", reason: errorText(error), update, phase: "install" });
    }
  })();
}

/**
 * Opens the release page of the update through the app's existing https launcher (the shell
 * channel, with the view's own `openUrl` capability as the fallback), as About's other links do.
 */
export function openRelease(): void {
  const target = updateTarget();
  const url = target === null ? "" : target.url.trim();
  if (url === "" || !/^https:\/\//i.test(url)) return;
  try {
    host.post("ada.shell.openUrl", { url });
    return;
  } catch {
    void openUrl(url).catch(() => undefined);
  }
}

/** The channel changed: a stored answer no longer describes this build. */
export function forgetUpdateCheck(): void {
  checkSeq += 1;
  downloadSeq += 1;
  downloadBusy = false;
  manualInFlight = false;
  updateAvailable.set(false);
  state.set({ kind: "idle" });
}

/**
 * Starts the automatic check when the views connect and repeats it every six hours. Quiet failures
 * never surface; a staged or downloading update is not disturbed by the timer.
 */
export function connectUpdates(): void {
  if (connected) return;
  connected = true;
  void runCheck(true);
  setInterval(() => {
    const now = state();
    if (manualInFlight) return;
    if (now.kind === "checking" || now.kind === "downloading" || now.kind === "ready" || now.kind === "installing") return;
    if (now.kind === "error" && now.phase !== "check") return;
    void runCheck(true);
  }, SIX_HOURS_MS);
}
