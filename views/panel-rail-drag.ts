// The order of the dock rail glyphs: destination math from the real rows measured by onLayout,
// separators included. Pure functions so the drag math is tested apart from the pointer events.

/** A rail child's frame in the scroll content, reported by `onLayout`. */
export interface RailRowBox {
  top: number;
  height: number;
}

/** Height assumed for a rail glyph before its row has been laid out (`size-10`). */
export const PANEL_ROW_FALLBACK_HEIGHT = 40;
/** Gap between rail children (`gap-1` in the rail scroll content). */
export const PANEL_ROW_GAP = 4;
/** Height assumed for a group separator before it has been laid out (`h-px` plus its margins). */
export const PANEL_SEPARATOR_FALLBACK_HEIGHT = 9;

/** Moves the id at `from` to `to`; `null` when nothing changes or the indices are out of range. */
export function movePanelTo(ids: readonly string[], from: number, to: number): string[] | null {
  if (from < 0 || from >= ids.length || to < 0 || to >= ids.length || from === to) return null;
  const next = ids.slice();
  const [moved] = next.splice(from, 1);
  next.splice(to, 0, moved!);
  return next;
}

/**
 * The centre of each rail glyph in the scroll content. Measured rows report their real top in
 * the shared parent, so gaps and separators are already part of every centre. Until every row has
 * been measured, centres are rebuilt from the measured heights, the gap and the measured separator
 * heights between groups.
 */
export function panelRailCenters(
  ids: readonly string[],
  boxes: ReadonlyMap<string, RailRowBox>,
  separatorKeys: readonly (string | null)[] = [],
): number[] {
  const measured: number[] = [];
  let complete = true;
  for (const id of ids) {
    const box = boxes.get(id);
    if (box === undefined || !Number.isFinite(box.top) || !Number.isFinite(box.height) || box.height <= 0) {
      complete = false;
      break;
    }
    measured.push(box.top + box.height / 2);
  }
  if (complete) return measured;
  const centers: number[] = [];
  let top = 0;
  ids.forEach((id, index) => {
    if (index > 0) {
      top += PANEL_ROW_GAP;
      const separatorKey = separatorKeys[index] ?? null;
      if (separatorKey !== null) {
        const separator = boxes.get(separatorKey);
        const height =
          separator !== undefined && Number.isFinite(separator.height) && separator.height > 0
            ? separator.height
            : PANEL_SEPARATOR_FALLBACK_HEIGHT;
        top += height + PANEL_ROW_GAP;
      }
    }
    const box = boxes.get(id);
    const height =
      box !== undefined && Number.isFinite(box.height) && box.height > 0
        ? box.height
        : PANEL_ROW_FALLBACK_HEIGHT;
    centers.push(top + height / 2);
    top += height;
  });
  return centers;
}

/**
 * The index a dragged glyph lands at: its centre starts on its own row and moves by `deltaY`;
 * crossing the midpoint to the next (or previous) row moves the destination one place.
 */
export function panelDragTarget(centers: readonly number[], from: number, deltaY: number): number {
  if (from < 0 || from >= centers.length) return from;
  const dragged = centers[from]! + deltaY;
  let target = from;
  while (target < centers.length - 1 && dragged > (centers[target]! + centers[target + 1]!) / 2) target++;
  while (target > 0 && dragged < (centers[target - 1]! + centers[target]!) / 2) target--;
  return target;
}
