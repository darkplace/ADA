// The order of the projects in the sidebar: moving one by menu, and the destination of a drag
// from the row heights the rows report. Pure functions so the drag math can be tested apart from
// the pointer events.

/** The row height assumed while a row has not been laid out yet (a sidebar row is `h-8`). */
export const PROJECT_ROW_FALLBACK_HEIGHT = 32;
/** The gap between sidebar project rows (`gap-0.5` in the tree's list). */
export const PROJECT_ROW_GAP = 2;

/** Moves the item at `from` to `to`, returning the new order or `null` when nothing changes. */
export function moveProjectTo(ids: readonly string[], from: number, to: number): string[] | null {
  if (from < 0 || from >= ids.length || to < 0 || to >= ids.length || from === to) return null;
  const next = ids.slice();
  const [moved] = next.splice(from, 1);
  next.splice(to, 0, moved!);
  return next;
}

/** Moves `id` by `delta` places (Move up/Move down); `null` at the ends or for an unknown id. */
export function moveProjectBy(ids: readonly string[], id: string, delta: number): string[] | null {
  const from = ids.indexOf(id);
  if (from < 0) return null;
  const to = from + delta;
  if (to < 0 || to >= ids.length) return null;
  return moveProjectTo(ids, from, to);
}

/** The vertical centre of each row, from the row heights (top of the list is 0). */
export function projectRowCenters(heights: readonly number[], gap: number = PROJECT_ROW_GAP): number[] {
  const centers: number[] = [];
  let top = 0;
  for (const height of heights) {
    const rowHeight = Number.isFinite(height) && height > 0 ? height : PROJECT_ROW_FALLBACK_HEIGHT;
    centers.push(top + rowHeight / 2);
    top += rowHeight + gap;
  }
  return centers;
}

/**
 * The index a dragged row lands at: its centre starts on its own row and moves by `deltaY`;
 * crossing the midpoint to the next (or previous) row moves the destination one place.
 */
export function dragTargetIndex(centers: readonly number[], fromIndex: number, deltaY: number): number {
  if (fromIndex < 0 || fromIndex >= centers.length) return fromIndex;
  const dragged = centers[fromIndex]! + deltaY;
  let target = fromIndex;
  while (target < centers.length - 1 && dragged > (centers[target]! + centers[target + 1]!) / 2) target++;
  while (target > 0 && dragged < (centers[target - 1]! + centers[target]!) / 2) target--;
  return target;
}
