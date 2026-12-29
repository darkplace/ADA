import { computed, cleanup, Scroll, signal, View, type JSX } from "nsh";
import {
  bindTranscriptScroll,
  isFollowingTranscript,
  noteTranscriptContent,
  noteTranscriptDrag,
  noteTranscriptScroll,
  noteTranscriptViewport,
  shiftTranscriptScroll,
  transcriptScroll,
} from "../../chat";

export const TIMELINE_ESTIMATE = 72;
export const TIMELINE_OVERSCAN = 800;
const MIN_OVERSCAN_ITEMS = 6;

/** Each entry's top offset, and the total height as the last element (`n + 1` numbers). */
export function timelineOffsets(
  ids: readonly string[],
  measured: ReadonlyMap<string, number>,
  estimate = TIMELINE_ESTIMATE,
): number[] {
  const out = new Array<number>(ids.length + 1);
  out[0] = 0;
  for (let i = 0; i < ids.length; i += 1) {
    out[i + 1] = out[i]! + (measured.get(ids[i]!) ?? estimate);
  }
  return out;
}

function firstEndingBelow(offs: readonly number[], y: number): number {
  let lo = 0;
  let hi = offs.length - 1;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (offs[mid + 1]! <= y) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

export interface TimelineSlice {
  start: number;
  end: number;
  before: number;
  after: number;
}

/** The entries meeting `[scrollTop - overscan, scrollTop + viewport + overscan]` with at least `minItems` overscan. */
export function sliceTimeline(
  offs: readonly number[],
  scrollTop: number,
  viewport: number,
  overscan = TIMELINE_OVERSCAN,
  minItems = MIN_OVERSCAN_ITEMS,
): TimelineSlice {
  const n = offs.length - 1;
  if (n <= 0) return { start: 0, end: 0, before: 0, after: 0 };
  const visStart = Math.min(firstEndingBelow(offs, Math.max(0, scrollTop)), n - 1);
  const visEnd = Math.min(n, Math.max(visStart + 1, firstEndingBelow(offs, Math.max(0, scrollTop) + viewport) + 1));
  const startPx = firstEndingBelow(offs, Math.max(0, scrollTop - overscan));
  const endPx = firstEndingBelow(offs, Math.max(0, scrollTop) + viewport + overscan) + 1;
  const start = Math.max(0, Math.min(startPx, visStart - minItems, n - 1));
  const end = Math.min(n, Math.max(start + 1, endPx, visEnd + minItems));
  return { start, end, before: offs[start]!, after: offs[n]! - offs[end]! };
}

/** Height added above previously visible items when older entries are prepended. */
export function addedAboveHeight(
  oldIds: readonly string[],
  oldOffs: readonly number[],
  newIds: readonly string[],
  newOffs: readonly number[],
): number {
  if (oldIds.length === 0 || oldIds[0] === newIds[0]) return 0;
  const at = new Map(newIds.map((id, index) => [id, index]));
  for (let j = 0; j < Math.min(oldIds.length, 8); j += 1) {
    const k = at.get(oldIds[j]!);
    if (k !== undefined) return Math.max(0, newOffs[k]! - oldOffs[j]!);
  }
  return 0;
}

/**
 * Windowed conversation timeline with overscan, measured row heights, top/bottom spacers,
 * and scroll anchoring when older messages (`loadOlder`) are prepended above the viewport.
 */
export function VirtualTimeline<T extends { id: string }>(props: {
  items: readonly T[];
  render: (item: () => T) => JSX.Element;
  onNearTop?: () => void;
  header?: () => JSX.Element;
  footer?: () => JSX.Element;
  empty?: () => JSX.Element;
  /** The setting that lets the history use the whole card; otherwise it is a centred column. */
  wide?: boolean;
}) {
  const heights = new Map<string, number>();
  const measureTick = signal(0);
  let pendingFlush = false;
  let headerHeight = 0;
  let prevLayout: { ids: string[]; offs: number[] } = { ids: [], offs: [0] };
  let userHasScrolled = false;
  cleanup(() => {
    bindTranscriptScroll(null);
  });

  const scheduleMeasureFlush = (): void => {
    if (pendingFlush) return;
    pendingFlush = true;
    queueMicrotask(() => {
      pendingFlush = false;
      measureTick.set(measureTick() + 1);
    });
  };

  const noteRowSize = (id: string, height: number): void => {
    if (!Number.isFinite(height) || height <= 0) return;
    const prev = heights.get(id);
    if (prev !== undefined && Math.abs(prev - height) < 0.5) return;
    const scrollTop = transcriptScroll.scrollTop();
    if (!isFollowingTranscript() && scrollTop > 0) {
      const idx = prevLayout.ids.indexOf(id);
      if (idx >= 0 && (prevLayout.offs[idx + 1] ?? 0) <= scrollTop) {
        shiftTranscriptScroll(height - (prev ?? TIMELINE_ESTIMATE));
      }
    }
    heights.set(id, height);
    scheduleMeasureFlush();
  };

  const noteHeaderSize = (height: number): void => {
    if (!Number.isFinite(height) || height < 0) return;
    if (headerHeight > 0 && Math.abs(height - headerHeight) >= 0.5 && !isFollowingTranscript()) {
      shiftTranscriptScroll(height - headerHeight);
    }
    headerHeight = height;
  };

  const windowed = computed(() => {
    measureTick();
    const items = props.items;
    const ids = items.map((item) => item.id);
    if (prevLayout.ids.length > 0 && ids.length > 0) {
      const idSet = new Set(ids);
      if (!prevLayout.ids.some((id) => idSet.has(id))) {
        heights.clear();
        userHasScrolled = false;
      }
    }
    const offs = timelineOffsets(ids, heights, TIMELINE_ESTIMATE);
    if (prevLayout.ids.length > 0 && !isFollowingTranscript()) {
      const deltaAbove = addedAboveHeight(prevLayout.ids, prevLayout.offs, ids, offs);
      if (deltaAbove > 0) {
        queueMicrotask(() => shiftTranscriptScroll(deltaAbove));
      }
    }
    prevLayout = { ids, offs };
    const viewport = transcriptScroll.viewport() > 0 ? transcriptScroll.viewport() : 800;
    return sliceTimeline(offs, transcriptScroll.scrollTop(), viewport, TIMELINE_OVERSCAN, MIN_OVERSCAN_ITEMS);
  });

  return (
    <Scroll
      accessibilityLabel="timeline"
      class="min-h-0 min-w-0 flex-1 overflow-hidden"
      contentInset={{ bottom: transcriptScroll.transcriptTail() }}
      ref={bindTranscriptScroll}
      onLayout={(event) => noteTranscriptViewport(event.bounds.size.height)}
      onScroll={(event) => {
        noteTranscriptScroll(event);
        if (event.offset.y > 0) userHasScrolled = true;
        if (userHasScrolled && !isFollowingTranscript() && event.offset.y < TIMELINE_OVERSCAN) {
          props.onNearTop?.();
        }
      }}
      onScrollDragStart={(event) => noteTranscriptDrag(event.offset.y)}
    >
      <View
        class={`w-full shrink-0 px-6 py-3 ${props.wide === true ? "" : "mx-auto max-w-3xl"}`}
        onLayout={(event) => noteTranscriptContent(event.bounds.origin.y + event.bounds.size.height)}
      >
        <View class="pb-3" onLayout={(event) => noteHeaderSize(event.bounds.size.height)}>
          {props.header?.()}
        </View>
        {props.items.length === 0 ? (
          (props.empty?.() ?? null)
        ) : (
          <View>
            {windowed().before > 0 ? (
              <View style={{ height: windowed().before }} accessibilityLabel="timeline-spacer-top" />
            ) : null}
            {props.items.slice(windowed().start, windowed().end).map((item) => (
              <View class="pb-3" onLayout={(event) => noteRowSize(item.id, event.bounds.size.height)}>
                {props.render(() => item)}
              </View>
            ))}
            {windowed().after > 0 ? (
              <View style={{ height: windowed().after }} accessibilityLabel="timeline-spacer-bottom" />
            ) : null}
          </View>
        )}
        {props.footer?.()}
      </View>
    </Scroll>
  );
}
