// New project state and rules: destination (folder, file or URL), intent classification via
// `ada.intent.classify`, starter refinement via `ada.starter.refine`, native file/folder pickers,
// GOAL_FAMILIES, analysis, goal, name and advanced settings. Aligned with legacy `views/NewProject.tsx`.
import { effect, host, signal } from "nsh";
import { createEpoch, createMode, formError, lang, projectDraft, saving, setCreateGate, setProjectField, submitForm, t } from "./store";

export const PRIVATE_GOAL = "unlock";

export type WizardStep = 1 | 2 | 3;

export const SOURCES = ["folder", "url", "file"] as const;
export type Source = (typeof SOURCES)[number];

export const GOAL_FAMILIES = [
  { id: "start", labelKey: "action.family.start", goals: ["create"] },
  { id: "understand", labelKey: "action.family.understand", goals: ["understand", "compare"] },
  { id: "build", labelKey: "action.family.build", goals: ["reimplement", "recomp", "port"] },
  { id: "change", labelKey: "action.family.change", goals: ["integrate", "debug", "unlock"] },
  { id: "protect", labelKey: "action.family.protect", goals: ["malware", "security"] },
  { id: "extract", labelKey: "action.family.extract", goals: ["extract"] },
] as const;

export const wizardStep = signal<WizardStep>(1);
export const stepError = signal<string | null>(null);
export const npPicked = signal(false);
export const npError = signal<string | null>(null);
export const parentFolder = signal<string | null>(null);
export const urlDraft = signal("");
export const urlError = signal("");
export const urlSettled = signal(false);
export const intentOpen = signal(false);

// Intent state
export const intentText = signal("");
export const intentBusy = signal(false);
export const intentError = signal<string | null>(null);
export interface Candidate {
  goal: string;
  confidence: number;
  prompt: string;
}
export interface IntentFacets {
  artifact: string;
  source: string;
  outcome: string;
  deliverable?: string;
}
export interface IntentSuggestion {
  resolved?: boolean;
  confident: boolean;
  facets: IntentFacets;
  candidates: Candidate[];
}
export const suggestion = signal<IntentSuggestion | null>(null);
export const starterPrompt = signal<{ goal: string; text: string } | null>(null);
export const refining = signal(false);

// Analysis state (for malware goal)
export interface AnalysisReport {
  id: string;
  verdict: string;
  score: number;
  steps: number;
}
export const analysis = signal<AnalysisReport | null>(null);
export const analysisBusy = signal(false);

/** The name the last pass over the Source step filled in, so a changed source can replace it but a typed name stays. */
let lastDerived = "";

let seq = 0;
let pendingIntentId: string | null = null;
let pendingIntentTimer: ReturnType<typeof setTimeout> | null = null;
let pendingRefineId: string | null = null;
let pendingRefineTimer: ReturnType<typeof setTimeout> | null = null;
let pendingFolderReq: { id: string; mode: "target" | "parent" } | null = null;
let pickingTargetFile = false;
let connected = false;

effect(() => {
  createEpoch();
  wizardStep.set(1);
  stepError.set(null);
  npPicked.set(false);
  npError.set(null);
  parentFolder.set(null);
  urlDraft.set("");
  urlError.set("");
  urlSettled.set(false);
  intentOpen.set(false);
  intentText.set("");
  intentBusy.set(false);
  intentError.set(null);
  suggestion.set(null);
  starterPrompt.set(null);
  refining.set(false);
  analysis.set(null);
  analysisBusy.set(false);
  lastDerived = "";
  pendingIntentId = null;
  pendingRefineId = null;
  pendingFolderReq = null;
  pickingTargetFile = false;
});

/** The legacy `nameFrom`: the last segment of the path without its extension. */
export function nameFrom(path: string): string {
  const last =
    path
      .replace(/[\\/]+$/, "")
      .split(/[\\/]/)
      .pop() ?? "";
  return last.replace(/\.[^.]{1,8}$/, "") || last;
}

/** An http or https address that names a host. */
export const isWebUrl = (text: string): boolean => /^https?:\/\/[^\s/?#]+\S*$/i.test(text);

/** The host of an http or https address, without credentials or port. */
export function hostOf(url: string): string {
  const rest = url.replace(/^https?:\/\//i, "");
  const authority = rest.split(/[/?#]/)[0] ?? "";
  return (authority.split("@").pop() ?? "").replace(/:\d+$/, "");
}

const source = (): string => projectDraft().targetKind;
const path = (): string => projectDraft().targetPath.trim();

/** What the name becomes when the person leaves it empty: the file or folder name, or the URL's host. */
export function derivedName(): string {
  if (source() === "url") return hostOf(path());
  if (source() === "folder" || source() === "file") return nameFrom(path());
  return "";
}

/** The name the project is created with: the typed one, else the derived one, else the default name. */
export const effectiveName = (): string => projectDraft().name.trim() || derivedName() || t("np.untitled");

/** What still blocks Create, each as a dictionary key; empty means it can be posted. */
export function blockers(): string[] {
  const d = projectDraft();
  const out: string[] = [];
  if (d.goal.trim() === "") out.push("np.summary.needGoal");
  if (d.goal === "create") {
    if (d.name.trim() === "" || d.brief.trim() === "") out.push("setup.stepNotReady");
  } else {
    if (d.targetPath.trim() === "") out.push("np.summary.needTarget");
    if (d.model.trim() === "") out.push("np.summary.missing");
    if (d.goal === PRIVATE_GOAL && !d.privateUseAcknowledged) out.push("np.summary.needConsent");
  }
  return out;
}

export const canCreate = (): boolean => !saving() && (
  createMode() === "app"
    ? projectDraft().goal === "create" && projectDraft().name.trim() !== "" && projectDraft().brief.trim() !== ""
    : blockers().length === 0 && !analysisBusy()
);

export function pickSource(kind: Source): void {
  const d = projectDraft();
  projectDraft.set({ ...d, targetKind: kind, targetPath: d.targetKind !== kind ? "" : d.targetPath });
  npPicked.set(true);
  npError.set(null);
  stepError.set(null);
  if (kind !== "url") {
    urlSettled.set(false);
    urlError.set("");
  }
}

/** A goal other than the private one never carries the acknowledgement along. */
export function pickGoal(goal: string): void {
  const d = projectDraft();
  projectDraft.set({ ...d, goal, privateUseAcknowledged: goal === PRIVATE_GOAL ? d.privateUseAcknowledged : false });
  npError.set(null);
  stepError.set(null);
  if (starterPrompt() && starterPrompt()?.goal !== goal) {
    starterPrompt.set(null);
  }
}

/** Selects a goal in the unified wizard and keeps `createMode` aligned (`app` for `create`, else `reverse`). */
export function chooseGoal(goal: string): void {
  if (goal === "create") {
    createMode.set("app");
    pickGoal("create");
  } else if (goal.trim() !== "") {
    createMode.set("reverse");
    pickGoal(goal);
  } else {
    pickGoal("");
  }
  formError.set(null);
}

export function typeTarget(text: string): void {
  setProjectField("targetPath", text);
  npError.set(null);
  stepError.set(null);
  const next = derivedName();
  const name = projectDraft().name;
  if (name === "" || name === lastDerived) setProjectField("name", next);
  lastDerived = next;
}

export function submitUrl(): void {
  const u = urlDraft().trim();
  if (!isWebUrl(u)) {
    urlError.set("np.urlInvalid");
    return;
  }
  urlError.set("");
  pickSource("url");
  typeTarget(u);
  urlSettled.set(true);
}

export function resetTarget(): void {
  npPicked.set(false);
  urlSettled.set(false);
  typeTarget("");
  urlDraft.set("");
  urlError.set("");
  stepError.set(null);
}

export const step1Ready = (): boolean => projectDraft().goal.trim() !== "";

export function step2Ready(): boolean {
  const d = projectDraft();
  if (d.goal.trim() === "") return false;
  if (d.goal === "create") return d.name.trim() !== "" && d.brief.trim() !== "";
  if (d.targetPath.trim() === "") return false;
  if (d.goal === PRIVATE_GOAL && !d.privateUseAcknowledged) return false;
  return true;
}

export function canVisitStep(step: WizardStep): boolean {
  if (step === 1) return true;
  if (step === 2) return step1Ready();
  return step1Ready() && step2Ready();
}

export function goToStep(step: WizardStep): void {
  if (!canVisitStep(step)) return;
  stepError.set(null);
  wizardStep.set(step);
}

export function nextStep(): void {
  const cur = wizardStep();
  if (cur === 1) {
    if (!step1Ready()) {
      stepError.set("np.summary.needGoal");
      return;
    }
    stepError.set(null);
    wizardStep.set(2);
    return;
  }
  if (cur === 2) {
    const d = projectDraft();
    if (d.goal === "create") {
      if (d.name.trim() === "" || d.brief.trim() === "") {
        stepError.set("setup.stepNotReady");
        return;
      }
    } else {
      if (d.targetPath.trim() === "") {
        stepError.set("np.summary.needTarget");
        return;
      }
      if (d.goal === PRIVATE_GOAL && !d.privateUseAcknowledged) {
        stepError.set("np.summary.needConsent");
        return;
      }
    }
    stepError.set(null);
    wizardStep.set(3);
  }
}

export function prevStep(): void {
  const cur = wizardStep();
  if (cur > 1) {
    stepError.set(null);
    wizardStep.set((cur - 1) as WizardStep);
  }
}

/** Requests native folder picker via `ada.fs.pickFolder`. */
export function pickTargetFolder(): void {
  const id = `np-folder-${++seq}`;
  pendingFolderReq = { id, mode: "target" };
  npError.set(null);
  try {
    host.post("ada.fs.pickFolder", { requestId: id, title: t("np.target.folder") });
  } catch {
    pendingFolderReq = null;
  }
}

/** Requests native file picker via `ada.fs.pickFile`. */
export function pickTargetFile(): void {
  pickingTargetFile = true;
  npError.set(null);
  try {
    host.post("ada.fs.pickFile", { title: t("np.target.file"), multiple: false });
  } catch {
    pickingTargetFile = false;
  }
}

/** Requests custom project parent folder via `ada.fs.pickFolder`. */
export function pickParentFolder(): void {
  const id = `np-parent-${++seq}`;
  pendingFolderReq = { id, mode: "parent" };
  npError.set(null);
  try {
    host.post("ada.fs.pickFolder", { requestId: id, title: t("np.chooseFolder") });
  } catch {
    pendingFolderReq = null;
  }
}

export function useAppDataFolder(): void {
  parentFolder.set(null);
  setProjectField("folder", "");
}

/** Posts `ada.intent.classify` to the host and updates `suggestion` / `starterPrompt`. */
export function classifyIntent(): void {
  const text = intentText().trim();
  if (text.length < 3) {
    intentError.set("intent.error.short");
    return;
  }
  if (pendingIntentTimer !== null) clearTimeout(pendingIntentTimer);
  const requestId = `intent-${++seq}`;
  pendingIntentId = requestId;
  intentBusy.set(true);
  intentError.set(null);
  suggestion.set(null);

  const d = projectDraft();
  const payload: Record<string, unknown> = {
    requestId,
    intent: text,
    language: lang(),
  };
  if (d.targetPath.trim() !== "" && d.targetKind) {
    payload.targetKind = d.targetKind;
  }

  try {
    host.post("ada.intent.classify", payload);
  } catch {
    pendingIntentId = null;
    intentBusy.set(false);
    intentError.set("work.error");
    return;
  }

  pendingIntentTimer = setTimeout(() => {
    if (pendingIntentId === requestId) {
      pendingIntentId = null;
      intentBusy.set(false);
      intentError.set("work.error");
    }
  }, 60_000);
}

/** Posts `ada.starter.refine` to refine the starter task request with the configured model. */
export function refineStarter(): void {
  const current = starterPrompt();
  if (!current || refining()) return;
  if (pendingRefineTimer !== null) clearTimeout(pendingRefineTimer);
  const requestId = `refine-${++seq}`;
  pendingRefineId = requestId;
  refining.set(true);
  intentError.set(null);

  try {
    host.post("ada.starter.refine", {
      requestId,
      prompt: current.text,
      language: lang(),
    });
  } catch {
    pendingRefineId = null;
    refining.set(false);
    intentError.set("work.error");
    return;
  }

  pendingRefineTimer = setTimeout(() => {
    if (pendingRefineId === requestId) {
      pendingRefineId = null;
      refining.set(false);
      intentError.set("work.error");
    }
  }, 125_000);
}

export function runAnalysis(): void {
  analysisBusy.set(true);
  setTimeout(() => {
    analysis.set({
      id: "report-1",
      verdict: "suspicious",
      score: 75,
      steps: 8,
    });
    analysisBusy.set(false);
  }, 100);
}

/** Connects host listeners for `NewProject` (`ada.intent.classify`, `ada.starter.refine`, `ada.fs.pickFolder`, `ada.fs.picked`). */
export function connectNewProject(): void {
  if (connected) return;
  connected = true;

  host.on<{
    requestId?: unknown;
    suggestion?: IntentSuggestion;
    error?: unknown;
  }>("ada.intent.classify", (event) => {
    if (pendingIntentId === null || event?.requestId !== pendingIntentId) return;
    pendingIntentId = null;
    if (pendingIntentTimer !== null) {
      clearTimeout(pendingIntentTimer);
      pendingIntentTimer = null;
    }
    intentBusy.set(false);
    if (typeof event?.error === "string" && event.error !== "") {
      intentError.set(event.error);
      return;
    }
    const res = event?.suggestion;
    if (!res || !Array.isArray(res.candidates)) {
      intentError.set("work.error");
      return;
    }
    suggestion.set(res);
    if (res.confident && res.candidates.length > 0) {
      const top = res.candidates[0]!;
      chooseGoal(top.goal);
      starterPrompt.set({ goal: top.goal, text: top.prompt });
      setProjectField("starterRequest", top.prompt);
    } else {
      chooseGoal("");
      starterPrompt.set(null);
    }
  });

  host.on<{
    requestId?: unknown;
    text?: unknown;
    error?: unknown;
  }>("ada.starter.refine", (event) => {
    if (pendingRefineId === null || event?.requestId !== pendingRefineId) return;
    pendingRefineId = null;
    if (pendingRefineTimer !== null) {
      clearTimeout(pendingRefineTimer);
      pendingRefineTimer = null;
    }
    refining.set(false);
    if (typeof event?.error === "string" && event.error !== "") {
      intentError.set(event.error);
      return;
    }
    if (typeof event?.text === "string" && event.text.trim() !== "") {
      const cur = starterPrompt();
      if (cur) starterPrompt.set({ goal: cur.goal, text: event.text });
      setProjectField("starterRequest", event.text);
    }
  });

  host.on<{
    requestId?: unknown;
    path?: unknown;
    error?: unknown;
  }>("ada.fs.pickFolder", (event) => {
    if (pendingFolderReq === null) return;
    if (typeof event?.requestId === "string" && event.requestId !== pendingFolderReq.id) return;
    const mode = pendingFolderReq.mode;
    pendingFolderReq = null;
    if (typeof event?.error === "string" && event.error !== "") {
      npError.set(event.error);
      return;
    }
    if (typeof event?.path === "string" && event.path.trim() !== "") {
      if (mode === "target") {
        pickSource("folder");
        typeTarget(event.path);
      } else {
        parentFolder.set(event.path);
        setProjectField("folder", event.path);
      }
    }
  });

  host.on<{
    action?: unknown;
    paths?: unknown;
    cancelled?: unknown;
    error?: unknown;
  }>("ada.fs.picked", (event) => {
    if (!pickingTargetFile || event?.action !== "ada.fs.pickFile") return;
    pickingTargetFile = false;
    if (event.cancelled === true) return;
    if (typeof event.error === "string" && event.error !== "") {
      npError.set(event.error);
      return;
    }
    const paths = Array.isArray(event.paths)
      ? event.paths.filter((p): p is string => typeof p === "string" && p !== "")
      : [];
    if (paths.length > 0) {
      pickSource("file");
      typeTarget(paths[0]!);
    }
  });
}

/**
 * Settles the draft the way the contract wants it (the effective name, a trimmed path, none for no target)
 * and says whether Create may post.
 */
function settleDraft(): boolean {
  if (!canCreate()) return false;
  if (createMode() === "app") return true;
  const d = projectDraft();
  projectDraft.set({
    ...d,
    name: effectiveName(),
    targetPath: d.goal === "create" ? "-" : d.targetPath.trim(),
    targetKind: d.goal === "create" ? "none" : d.targetKind,
    model: d.model.trim(),
  });
  return true;
}

setCreateGate(settleDraft);

/** Create: posts `ada.project.create` through `submitForm`. */
export const createProject = (): void => submitForm();
