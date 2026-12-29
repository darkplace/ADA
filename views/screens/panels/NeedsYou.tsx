import { Scroll, Text, View } from "nsh";
import { Button } from "nsh/base";
import { GLYPH_SIZE, Glyph, type GlyphTone } from "../../glyph";
import type { IconName } from "../../icons";
import { needsBoardState, needsCount, needsItems, openNeedsItem, type NeedsKind } from "../../needs-you";
import { t } from "../../store";
import { DISABLED, FOCUS, round } from "../../ui/kit";
import { Badge, EmptyState, ErrorBanner, type BadgeTone } from "../../ui/surfaces";

interface ItemStyle {
  icon: IconName;
  glyphTone: GlyphTone;
  badgeTone: BadgeTone;
  tileBg: string;
}

const ITEM_STYLE: Record<NeedsKind, ItemStyle> = {
  question: {
    icon: "CircleHelp",
    glyphTone: "primary",
    badgeTone: "info",
    tileBg: "border border-primary/25 bg-primary/15",
  },
  approval: {
    icon: "ShieldAlert",
    glyphTone: "warning",
    badgeTone: "warn",
    tileBg: "border border-warning/25 bg-warning/15",
  },
  awaiting: {
    icon: "Clock",
    glyphTone: "warning",
    badgeTone: "warn",
    tileBg: "border border-warning/25 bg-warning/15",
  },
  blocked: {
    icon: "ShieldAlert",
    glyphTone: "destructive",
    badgeTone: "bad",
    tileBg: "border border-destructive/25 bg-destructive/15",
  },
  human: {
    icon: "ShieldAlert",
    glyphTone: "warning",
    badgeTone: "warn",
    tileBg: "border border-warning/25 bg-warning/15",
  },
};

export function NeedsYou() {
  return (
    <Scroll class="min-h-0 flex-1" contentClass="gap-2.5 p-3.5" bounces={false}>
      <View class="flex-row flex-wrap items-center justify-between gap-2" accessibilityLabel="needs-header">
        <Text class="min-w-0 shrink text-xs font-medium uppercase tracking-wide text-muted-foreground">{t("builder.status.needs_you")}</Text>
        {needsCount() === null ? null : <Badge text={needsCount() ?? "0"} tone={(needsItems().length) > 0 ? "warn" : "neutral"} label="needs-count" />}
      </View>
      {needsBoardState() === "unavailable" ? <ErrorBanner text={t("usage.quotaUnavailable")} compact /> : null}
      {needsItems().length === 0 && needsBoardState() === "loading" ? (
        <Text class="px-2 py-1 text-sm text-muted-foreground">{t("work.loading")}</Text>
      ) : null}
      {needsItems().length === 0 && needsBoardState() === "ready" ? (
        <EmptyState icon="ShieldCheck" text={t("tui.list.empty")} />
      ) : null}
      {needsItems().map((item) => {
        const style = ITEM_STYLE[item.kind];
        const origin = t(item.originKey);
        return (
          <Button
            accessibilityLabel={[origin, item.project, item.title, item.prompt, item.reason].filter(Boolean).join(" · ")}
            onPress={() => openNeedsItem(item.projectId, item.taskId, item.kind)}
            class={`w-full min-w-0 flex-row items-start gap-3 border border-border/70 bg-card/80 p-3 text-start hover:border-primary/40 hover:bg-accent/50 ${round("card")} ${FOCUS} ${DISABLED}`}
          >
            <View class={`size-8 shrink-0 items-center justify-center ${round("control")} ${style.tileBg}`}>
              <Glyph name={style.icon} size={GLYPH_SIZE.card} tone={style.glyphTone} />
            </View>
            <View class="min-w-0 flex-1 gap-1">
              <View class="min-w-0 flex-row items-center justify-between gap-2">
                <Text class="min-w-0 flex-1 truncate text-xs font-medium text-muted-foreground">{item.project}</Text>
                <Badge text={origin} tone={style.badgeTone} label="needs-origin" />
              </View>
              <Text class="line-clamp-2 min-w-0 text-sm font-medium text-foreground">{item.title}</Text>
              {item.reason === "" || item.reason === origin ? null : (
                <Text class="line-clamp-2 min-w-0 text-xs text-muted-foreground">{item.reason}</Text>
              )}
              {item.prompt === null || item.prompt === "" ? null : (
                <Text class="line-clamp-2 min-w-0 text-xs text-muted-foreground">{item.prompt}</Text>
              )}
            </View>
            <View class="shrink-0 self-center">
              <Glyph name="ChevronRight" size={14} tone="neutral" />
            </View>
          </Button>
        );
      })}
    </Scroll>
  );
}
