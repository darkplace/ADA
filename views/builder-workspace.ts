// The Builder's wide workspace: a main-area surface beside the compact dock panel. Opening it
// keeps the current screen underneath; closing it returns to that screen untouched. The dock's
// `builder` panel and `panel-defs` contract do not change.
import { signal } from "nsh";

export type BuilderTabId = "build" | "media";

/** The view of the workspace (shared with the dock panel so a chosen tab follows the person). */
export const builderTab = signal<BuilderTabId>("build");

/** Whether the wide Builder workspace occupies the main area. */
export const builderWorkspaceOpen = signal(false);

export function openBuilderWorkspace(tab?: BuilderTabId): void {
  if (tab !== undefined) builderTab.set(tab);
  builderWorkspaceOpen.set(true);
}

export function closeBuilderWorkspace(): void {
  builderWorkspaceOpen.set(false);
}
