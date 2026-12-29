import { computed, keymap, signal } from "nsh";
import { go, openTaskView, orderedProviderRows, saveSettings, selectProject, screen, settingsSection, settings, settingStr, snapshot } from "./store";
import type { ChainTarget } from "./types";

export const projectSearch = signal("");
export const projectAscending = signal(true);
export const sessionSearch = signal("");
export const sessionState = signal("");
export const sessionDescending = signal(true);
export const sessionsTab = signal("history");
export const motoresTab = signal("chain");
export const specialistTab = signal("preferences");
export const projectStats = computed(() => ({
  total: snapshot().projects.length,
  withChain: snapshot().projects.filter(p => p.specialistChain > 0).length,
  goals: snapshot().choices.goals.map(goal => ({ goal, count: snapshot().projects.filter(p => p.goal === goal).length })),
}));
export const workspaceProjects = computed(() => snapshot().projects.filter(p => p.name.toLowerCase().includes(projectSearch().trim().toLowerCase()))
  .slice().sort((a,b) => (projectAscending() ? 1 : -1) * a.name.localeCompare(b.name) || a.id.localeCompare(b.id)));
export const sessionStats = computed(() => ({
  total: snapshot().tasks.length,
  states: [...new Set(snapshot().tasks.map(t => t.state))].sort().map(state => ({ state, count: snapshot().tasks.filter(t => t.state === state).length })),
  tokens: snapshot().tasks.reduce((sum,t) => sum + t.tokensIn + t.tokensOut, 0),
  cost: snapshot().tasks.reduce((sum,t) => sum + t.costUsd, 0),
}));
export const projectName = (id: string): string => snapshot().projects.find(p => p.id === id)?.name ?? id;
export const workspaceSessions = computed(() => snapshot().tasks.filter(t => (!sessionState() || t.state === sessionState()) &&
  [t.title, projectName(t.projectId)].some(s => s.toLowerCase().includes(sessionSearch().trim().toLowerCase())))
  .slice().sort((a,b) => (sessionDescending() ? b.updatedAt - a.updatedAt : a.updatedAt - b.updatedAt) || a.id.localeCompare(b.id)));
export function openWorkspaceProject(id: string): void { go("projects"); selectProject(id); }
export function openWorkspaceTask(projectId: string, taskId: string): void {
  if (snapshot().projects.some((project) => project.id === projectId)) selectProject(projectId);
  openTaskView(taskId);
}
export type Role = "orchestrator" | "specialist";
export const runtimeModels = (runtime: string): string[] => snapshot().workspaceChoices?.runtimes.find(r => r.id === runtime)?.models ?? [];
export const runtimeDefault = (runtime: string): string => snapshot().workspaceChoices?.runtimes.find(r=>r.id===runtime)?.defaultModel ?? runtimeModels(runtime)[0] ?? "";
export const providerModels = (id: string): string[] => snapshot().providers.find(p => p.id === id)?.models ?? [];
export function chain(role: Role): ChainTarget[] {
  const rows = settings()[`${role}Chain`];
  if (Array.isArray(rows) && rows.length) return rows as ChainTarget[];
  return role === "orchestrator" ? [{ provider: settingStr("provider"), model: settingStr("model"), effort: settingStr("orchestratorEffort") }]
    : [{ runtime: settingStr("specialistRuntime"), model: settingStr("specialistModel"), effort: settingStr("specialistEffort") }];
}
export function saveChain(role: Role, rows: ChainTarget[]): void {
  const first = rows[0];
  const patch: Record<string, unknown> = { [`${role}Chain`]: rows };
  if (first && role === "orchestrator") Object.assign(patch, {
    provider: first.provider, model: first.model, orchestratorEffort: first.effort ?? "default",
  });
  if (first && role === "specialist") Object.assign(patch, {
    specialistRuntime: first.runtime, specialistModel: first.model,
    ...(first.effort ? { specialistEffort: first.effort } : {}),
  });
  saveSettings(patch);
}
export function changeTarget(role: Role, at: number, target: ChainTarget): void {
  saveChain(role, chain(role).map((c,i) => i === at ? target : c));
}
export function moveTarget(role: Role, at: number, delta: number): void {
  const rows = chain(role).slice(); const to = at + delta;
  if (to < 0 || to >= rows.length) return;
  [rows[at], rows[to]] = [rows[to], rows[at]]; saveChain(role, rows);
}
export function removeTarget(role: Role, at: number): void { saveChain(role, chain(role).filter((_,i) => i !== at)); }
export function addTarget(role: Role): void {
  const target = role === "orchestrator" ? { provider: settingStr("provider"), model: settingStr("model"), effort: settingStr("orchestratorEffort") }
    : { runtime: settingStr("specialistRuntime"), model: settingStr("specialistModel"), effort: settingStr("specialistEffort") };
  saveChain(role, [...chain(role), target]);
}
export const orderedProviders = orderedProviderRows;

/** Alt+1/2 selects a Workspace page tab; Models retains its existing keyboard bindings. */
export function connectWorkspaceKeys(): void {
  const tab = (second: boolean) => {
    if (screen() !== "settings") return;
    if (settingsSection() === "sessions") sessionsTab.set(second ? "retention" : "history");
    if (settingsSection() === "motores") motoresTab.set(second ? "catalog" : "chain");
    if (settingsSection() === "specialist") specialistTab.set(second ? "chain" : "preferences");
  };
  keymap.bind({
    "alt+1": () => tab(false),
    "alt+2": () => tab(true),
  });
}
