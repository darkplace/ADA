import { computed, host, signal } from "nsh";
import { pendingApprovals, questionItems } from "./chat";
import { stateLabel, taskName } from "./screens/labels";
import { go, openTaskView, selectProject, snapshot, t } from "./store";

export type NeedsKind = "question" | "approval" | "awaiting" | "blocked" | "human";

export interface NeedsItem {
  kind: NeedsKind;
  originKey: string;
  projectId: string;
  taskId: string | null;
  project: string;
  title: string;
  reason: string;
  prompt: string | null;
}

interface BoardTask {
  projectId: string;
  taskId: string;
  title: string;
  reason: string | null;
  status: "todo" | "doing" | "review" | "done";
  blocked: boolean;
}

interface BoardReply {
  tasks: BoardTask[];
  unreadableProjects: string[];
}

const board = signal<BoardReply | "loading" | "unavailable">("loading");
const projects = computed(() => new Map(snapshot().projects.map((project) => [project.id, project.name])));

export const needsBoardState = computed(() => {
  const reply = board();
  return typeof reply === "string" ? reply : "ready";
});

export const needsItems = computed((): NeedsItem[] => {
  const covered = new Set<string>();
  const under = (taskId: string) => {
    covered.add(taskId);
  };
  const questions: NeedsItem[] = snapshot().tasks.flatMap((task) => {
    const project = projects().get(task.projectId);
    if (project === undefined) return [];
    return questionItems(task.id, task)
      .filter((item) => item.answered === undefined)
      .map((item) => {
        under(task.id);
        return {
          kind: "question" as const,
          originKey: "delegation.questions",
          projectId: task.projectId,
          taskId: task.id,
          project,
          title: taskName(task),
          reason: item.question.reason,
          prompt: item.question.prompt,
        };
      });
  });

  const approvals: NeedsItem[] = pendingApprovals().flatMap(({ taskId, approval }) => {
    const task = snapshot().tasks.find((row) => row.id === taskId);
    if (task === undefined) return [];
    const project = projects().get(task.projectId);
    if (project === undefined) return [];
    under(task.id);
    return [{
      kind: "approval" as const,
      originKey: "chat.approvalNeeded",
      projectId: task.projectId,
      taskId: task.id,
      project,
      title: taskName(task),
      reason: approval.tool || t("chat.approvalNeeded"),
      prompt: approval.summary || approval.detail || null,
    }];
  });

  const awaiting: NeedsItem[] = snapshot().tasks.flatMap((task) => {
    if (task.archived || task.state !== "awaiting-user" || covered.has(task.id)) return [];
    const project = projects().get(task.projectId);
    if (project === undefined) return [];
    return [{
      kind: "awaiting" as const,
      originKey: "setup.needsYou",
      projectId: task.projectId,
      taskId: task.id,
      project,
      title: taskName(task),
      reason: stateLabel("awaiting-user"),
      prompt: null,
    }];
  });

  const reply = board();
  if (typeof reply === "string") return [...questions, ...approvals, ...awaiting];
  const boardItems: NeedsItem[] = reply.tasks.flatMap((task) => {
    const project = projects().get(task.projectId);
    if (project === undefined) return [];
    return [{
      kind: task.blocked ? "blocked" as const : "human" as const,
      originKey: task.blocked ? "goal.status.blocked" : "needs.humanOnly",
      projectId: task.projectId,
      taskId: task.taskId,
      project,
      title: task.title,
      reason: task.reason ?? (task.blocked ? t("goal.status.blocked") : t("needs.humanOnly")),
      prompt: null,
    }];
  });
  return [...questions, ...approvals, ...awaiting, ...boardItems];
});

export const needsCount = computed(() => {
  const count = needsItems().length;
  return count > 0 || needsBoardState() === "ready" ? String(count) : null;
});

export function openNeedsItem(projectId: string, taskId: string | null, kind: NeedsKind = "question"): void {
  if (taskId !== null && snapshot().tasks.some((task) => task.id === taskId && task.projectId === projectId)) {
    openTaskView(taskId);
  } else if (projects().has(projectId)) {
    selectProject(projectId);
    go("tasks");
  }
}

let connected = false;
let reading = false;

export async function refreshNeedsBoard(): Promise<void> {
  if (reading) return;
  reading = true;
  try {
    const reply = await host.call<BoardReply>("ada.needs.board", null, { timeout: 0 });
    if (JSON.stringify(reply) !== JSON.stringify(board())) board.set(reply);
  } catch {
    board.set("unavailable");
  } finally {
    reading = false;
  }
}

export function connectNeedsYou(): void {
  if (connected) return;
  connected = true;
  // Agents write the boards outside the app, without emitting a snapshot.
  void refreshNeedsBoard();
  setInterval(refreshNeedsBoard, 5000);
}
