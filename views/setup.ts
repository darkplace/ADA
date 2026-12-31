// First-run Setup: which steps exist, whether each is ready, and what Finish does. Readiness is read
// from the snapshot the shell already sends (no probe of its own), by the same rule the shell applies
// in `ada.setup.complete`: a view never decides alone that setup is done (design.md, Readiness).
import { computed, host, signal } from "nsh";
import type { IconName } from "./icons";
import type { GlyphTone } from "./glyph";
import { addMutationHandler, availableProviderRows, go, providerAvailable, saveSettings, settingBool, settingNum, settingStr, snapshot, t } from "./store";
import type { Provider } from "./types";

export const SETUP_COMPLETE = "ada.setup.complete";

export type StepId = "preferences" | "orchestrator" | "specialist" | "extras";
export type StepState = "ready" | "needs" | "optional";

export interface StepMeta {
  id: StepId;
  key: string;
  icon: IconName;
  tone: GlyphTone;
  required: boolean;
}

/** The legacy steps, in the legacy order. Extras is optional. */
export const STEPS: StepMeta[] = [
  { id: "preferences", key: "setup.preferences", icon: "Languages", tone: "violet", required: true },
  { id: "orchestrator", key: "setup.orchestrator", icon: "Cpu", tone: "warning", required: true },
  { id: "specialist", key: "setup.specialist", icon: "Bot", tone: "success", required: true },
  { id: "extras", key: "setup.extras", icon: "Sparkles", tone: "primary", required: false },
];

/** The providers that count as a local inference route when they are usable (design.md, Readiness). */
export const LOCAL_PROVIDER_IDS = ["local", "custom"] as const;

/** The placeholder for the local engine endpoint in First Run and LocalBoost. */
export const LOCAL_ENDPOINT_PLACEHOLDER = "http://127.0.0.1:8080/v1";

export const setupStep = signal(0);
export const setupReview = signal(false);
/** True while the wizard was opened from Settings → About; the stored `setupCompleted` is never touched then. */
export const setupAgain = signal(false);
export const setupBusy = signal(false);
export const setupError = signal<string | null>(null);

/**
 * The wizard owns the window until `setupCompleted` is true, and whenever Settings reopened it. A snapshot
 * the shell never sent (revision 0) has no settings to complete, so it keeps the shell's own notice. It is a
 * `computed`, so the app swaps the wizard and the shell only when this flips, not on every settings edit.
 * `dev.skipSetup` (`ADA_SKIP_SETUP`, a capture hook) mounts the shell instead; it writes nothing, so Setup returns without it.
 */
export const setupOpen = computed(
  (): boolean =>
    setupAgain() || (snapshot().revision > 0 && snapshot().settings.setupCompleted !== true && snapshot().dev?.skipSetup !== true),
);

/** The catalog providers that can serve local inference, as the snapshot lists them. */
export const localProviders = (): Provider[] =>
  snapshot().providers.filter(
    (provider) =>
      provider.available === true &&
      ((LOCAL_PROVIDER_IDS as readonly string[]).includes(provider.id) || provider.id.startsWith("custom:")),
  );

/** Usable as the snapshot's real availability says: a saved key, CLI route or detected endpoint. */
export const providerUsable = (provider: Provider): boolean => providerAvailable(provider);

/** A local provider that is available with an address to call. */
export const localProviderReady = (provider: Provider): boolean => providerAvailable(provider) && provider.baseUrl !== "";

/** Local inference is ready through the boost (on, with an endpoint) or through a usable local provider with a base URL. */
export const inferenceReady = (): boolean =>
  (settingBool("localBoostEnabled") && settingStr("localEndpoint") !== "") || localProviders().some(localProviderReady);

/** The catalog and First Run show Ready when a local model is known/configured or the route is usable. */
export const localInferenceReady = (models: readonly string[]): boolean => models.length > 0 || inferenceReady();

/** The saved default provider is available and the default model is not empty. */
export const savedOrchestratorReady = (): boolean => {
  const snap = snapshot();
  const chosen = snap.providers.find((provider) => provider.id === snap.selectedProvider);
  return chosen !== undefined && providerAvailable(chosen) && snap.selectedModel.trim() !== "";
};

/** At least one provider is available in the snapshot: the step cannot be skipped then. */
export const hasAvailableProviders = (): boolean => availableProviderRows().length > 0;

/** Whether the orchestrator was explicitly skipped when no provider was available. */
export const orchestratorOmitted = (): boolean =>
  !hasAvailableProviders() && settingBool("orchestratorSkipped");

/** The orchestrator step is ready by a valid saved selection or, with none available, by explicit skip. */
const orchestratorReady = (): boolean => savedOrchestratorReady() || orchestratorOmitted();

/** Where the wizard shows the orchestrator: the saved selection, the explicit skip or None. */
export function orchestratorSelectionText(): string {
  const snap = snapshot();
  if (savedOrchestratorReady()) return `${snap.selectedProvider} · ${snap.selectedModel}`;
  if (orchestratorOmitted()) return t("setup.orchestratorSkipped");
  return t("common.none");
}

/** Skips the orchestrator step only when no provider is available; saves the mark and no provider/model. */
export function skipOrchestrator(): void {
  if (hasAvailableProviders()) return;
  saveSettings({ orchestratorSkipped: true });
}

export function stepReady(id: StepId): boolean {
  switch (id) {
    case "preferences":
      return settingStr("language") !== "" && settingStr("theme") !== "";
    case "orchestrator":
      return orchestratorReady();
    case "specialist": {
      const runtime = settingStr("specialistRuntime");
      return runtime === "" || runtime === "default" || settingStr("specialistModel") !== "";
    }
    case "extras":
      return settingBool("nativeNotifications") || settingNum("budgetMonthlyUsd") > 0 || settingNum("budgetTaskUsd") > 0;
    default:
      return true;
  }
}

export function stepState(step: StepMeta): StepState {
  if (!step.required) return stepReady(step.id) ? "ready" : "optional";
  return stepReady(step.id) ? "ready" : "needs";
}

const REQUIRED = STEPS.filter((step) => step.required);
export const requiredTotal = REQUIRED.length;
/** How many of the three required steps are ready (preferences, orchestrator, specialist). */
export const readyCount = (): number => REQUIRED.filter((step) => stepReady(step.id)).length;
export const allReady = (): boolean => readyCount() === requiredTotal;

/** Docker as the shell reports it; `unknown` (or nothing) is declared, never guessed. */
export function dockerState(): { known: boolean; status: string; reason: string } {
  const docker = snapshot().workspaceChoices?.docker;
  if (docker === undefined) return { known: false, status: "unknown", reason: "" };
  return { known: docker.status !== "unknown", status: docker.status, reason: docker.reason };
}

export function openSetupAgain(): void {
  setupStep.set(0);
  setupReview.set(false);
  setupError.set(null);
  setupAgain.set(true);
}

/** Leaves the wizard opened from Settings and lands on Settings again; nothing is written. */
export function closeSetup(): void {
  setupAgain.set(false);
  setupError.set(null);
  setupStep.set(0);
  setupReview.set(false);
  go("settings");
}

function postComplete(): boolean {
  setupError.set(null);
  setupBusy.set(true);
  try {
    host.post(SETUP_COMPLETE, {});
  } catch {
    setupBusy.set(false);
    setupError.set(t("work.error"));
    return false;
  }
  // The shell always answers; this only catches a shell that is gone.
  setTimeout(() => {
    if (setupBusy()) {
      setupBusy.set(false);
      setupError.set(t("work.error"));
    }
  }, 15000);
  return true;
}

/**
 * Finish. First run posts `ada.setup.complete` and waits for the shell (it validates the required
 * steps itself and answers with a snapshot, then a mutation); again mode has nothing to write and
 * returns to Settings.
 */
export function finishSetup(): void {
  if (!allReady() || setupBusy()) return;
  if (setupAgain()) {
    closeSetup();
    return;
  }
  postComplete();
}

/**
 * Skip. First run marks setup completed through the settings save with the values already there
 * (no provider/model writes); again mode returns to Settings without writing anything.
 */
export function skipSetup(): void {
  setupError.set(null);
  if (setupAgain()) {
    closeSetup();
    return;
  }
  setupStep.set(0);
  setupReview.set(false);
  saveSettings({ setupCompleted: true });
  go("projects");
}

/** Takes the shell's answer to Finish: the fresh snapshot already arrived, so `setupCompleted` is true by now. */
export function connectSetup(): void {
  addMutationHandler((result) => {
    if (result.action !== SETUP_COMPLETE) return false;
    setupBusy.set(false);
    if (!result.ok) {
      setupError.set(result.error);
      return true;
    }
    setupError.set(null);
    setupStep.set(0);
    setupReview.set(false);
    go("projects");
    return true;
  });
}
