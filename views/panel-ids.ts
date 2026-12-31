/**
 * Leaf module for shared panel ids. `panels.ts` and `panel-defs.tsx` both need them, and
 * `panel-defs.tsx` imports the panel screens, which call into `panels.ts` at module top level:
 * importing anything from `panel-defs.tsx` in `panels.ts` would recreate that cycle.
 */
export const DEFAULT_RAIL_IDS: readonly string[] = [
  "browser",
  "terminal",
  "notes",
  "work",
  "task-plan",
  "task-delegations",
  "task-quality",
  "task-recap",
  "usage",
  "system",
  "needs-you",
];
