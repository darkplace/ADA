import { cleanup, List, Text, View, type JSX } from "nsh";
import { Button } from "nsh/base";
import {
  bindTranscriptList,
  jumpTranscriptToEnd,
  noteTranscriptScroll,
  pendingTranscriptEntries,
  transcriptAway,
  TRANSCRIPT_FOLLOW_GAP,
} from "../../chat";
import { Glyph, GLYPH_SIZE } from "../../glyph";
import { settingBool, t } from "../../store";
import { DISABLED, fill, FOCUS, fullTip, round, Tip } from "../../ui/kit";
import { contentColumnClass } from "./column";

export const TIMELINE_ESTIMATE = 72;
const TIMELINE_LOAD_MORE_VIEWPORTS = 2;

/**
 * Conversation timeline owned by the native NSH `List`: bottom-aligned, keyed by stable row id,
 * with native anchoring and end-following (`maintainVisibleContentPosition`), native load-older
 * and a jump-to-new affordance that issues the list's own scroll-to-end command.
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
  cleanup(() => {
    bindTranscriptList(null);
  });
  const pending = () => pendingTranscriptEntries();
  const showJump = () => transcriptAway() && pending() > 0;
  return (
    <View class="relative min-h-0 min-w-0 flex-1 flex-col" accessibilityLabel="timeline">
      <List<T>
        accessibilityLabel="timeline-content"
        class={`min-h-0 min-w-0 flex-1 overflow-hidden ${contentColumnClass(props.wide === true)}`}
        contentStyle={{ paddingHorizontal: 24, paddingVertical: 12 }}
        each={props.items}
        keyExtractor={(item) => item.id}
        estimatedItemSize={TIMELINE_ESTIMATE}
        alignment="bottom"
        initialScrollAtEnd
        maintainVisibleContentPosition={settingBool("autoFollowStreaming") ? { autoscrollToBottomThreshold: TRANSCRIPT_FOLLOW_GAP } : {}}
        loadMoreAtStartThreshold={TIMELINE_LOAD_MORE_VIEWPORTS}
        onLoadMoreAtStart={() => props.onNearTop?.()}
        onScroll={(event) => noteTranscriptScroll(event)}
        ref={bindTranscriptList}
        header={props.header === undefined ? undefined : () => <View class="pb-3">{props.header?.()}</View>}
        footer={props.footer === undefined ? undefined : () => <View>{props.footer?.()}</View>}
        empty={props.empty === undefined ? undefined : () => <View>{props.empty?.()}</View>}
      >
        {(item) => (
          <View class="min-w-0 w-full pb-3">
            {props.render(item)}
          </View>
        )}
      </List>
      {showJump() ? (
        <View class="absolute bottom-3 end-6">
          <Tip tip={fullTip(t("chat.jumpToNewHint"))}>
            <Button
              accessibilityLabel="jump-to-new"
              onPress={jumpTranscriptToEnd}
              class={`flex-row items-center gap-1.5 border border-border bg-card px-3 py-1.5 shadow-md hover:bg-accent active:bg-accent/80 ${round("control")} ${FOCUS} ${DISABLED}`}
            >
              <Glyph name="ArrowDown" size={GLYPH_SIZE.badge} tone="neutral" />
              <Text class="text-xs font-medium text-foreground">{fill(t("chat.jumpToNew"), { n: pending() })}</Text>
            </Button>
          </Tip>
        </View>
      ) : null}
    </View>
  );
}
