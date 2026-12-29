// The names the app gives a goal, a target, a state and a task: the legacy's icons and keys, read
// from the dictionary, else the stored id. Not a surface: no view is drawn here.
import type { IconName } from "../icons";
import { t } from "../store";
import type { Task } from "../types";

/** The mark a goal wears in a header, a badge and a row: the legacy `GOAL_ICONS`. */
const GOAL_ICONS: Record<string, IconName> = {
  understand: "Map",
  compare: "GitCompare",
  extract: "PackageOpen",
  reimplement: "Code2",
  create: "FilePlus2",
  recomp: "Cpu",
  port: "MoveRight",
  integrate: "Plug",
  debug: "Bug",
  unlock: "Unlock",
  malware: "ShieldAlert",
  security: "ShieldCheck",
};

export const goalIcon = (goal: string): IconName => GOAL_ICONS[goal] ?? "Folder";

/** A name the dictionary has, else the stored id (a goal or a kind the legacy never named). */
function named(key: string, id: string): string {
  const text = t(key);
  return text === key ? id : text;
}

export const goalLabel = (goal: string): string => named(`goal.${goal}`, goal);
export const targetLabel = (kind: string): string => named(`tg.${kind}`, kind);

/** The state's name as the legacy `stateKey` gives it (`awaiting-user` is the one id with a dash). */
export const stateLabel = (state: string): string => named(`state.${state === "awaiting-user" ? "awaiting" : state}`, state);

/** What a task is called: its title, else the first line of its request. */
export const taskName = (task: Task): string => task.title || task.request.split("\n")[0].slice(0, 80) || task.id;
