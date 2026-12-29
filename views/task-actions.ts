import { host } from "nsh";
import type { Task } from "./types";

/** Toggle a flag without rewriting the task's other fields. */
export function setTaskFlag(task: Task, flag: "pinned" | "archived" | "inWork"): void {
  postTask(task.id, { [flag]: !task[flag] });
}

/** The sidebar's inline rename. */
export function renameTask(task: Task, title: string): void {
  postTask(task.id, { title });
}

function postTask(id: string, change: Partial<Pick<Task, "title" | "inWork" | "pinned" | "archived">>): void {
  try {
    host.post("ada.task.save", { id, ...change });
  } catch {
    // No host: nothing to save.
  }
}
