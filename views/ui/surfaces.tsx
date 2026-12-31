// The surfaces of the app: the card, the row, the fact, the stat, the badge, the empty state, the
// error and the toned panel. The catalogue has none of them, so each one is composed
// here with `View` and `Text` — from `nsh/base` when it exists — and shown once: no page draws its
// own card, its own badge or its own empty box.
//
// Legacy references: `components/ui/badge.tsx` (the five tones), `components/ui/section.tsx` (the
// card, the row with its 16 rem label column) and `components/common.tsx` (`TonePanel`).
import { signal, Text, token, View, type JSX, type ViewRef } from "nsh";
import { Accordion, AccordionHeader, AccordionItem, AccordionPanel, AccordionTrigger } from "nsh/base";
import { centerWidth } from "../panels";
import { GLYPH_SIZE, Glyph, GlyphTile, goalMark, stateMark, type ColorToken, type GlyphTone } from "../glyph";
import type { IconName } from "../icons";
import { compact, formError, t } from "../store";
import { ActionButton, corner, DISABLED, FOCUS, fullTip, HintBox, iconName, InfoHint, round, scopedFit, scopedTrack, Tip, type MarkName } from "./kit";

/** The card of the task panels: content inside a surface, so one corner tier below it. */
export const card = (): string => `border border-border/60 bg-background/40 p-2.5 ${round("card")}`;
/** A card nested inside another: one border level only, the recessed fill carries the step. */
export const insetCard = (): string => `bg-background/40 p-2.5 ${round("card")}`;
/** The solid card of the usage and system panels: a surface of its own. */
export const cardSolid = (): string => `border border-border/60 bg-card p-3 ${round("surface")}`;

// ---- Card and rows ----------------------------------------------------------------------------

/**
 * A titled card: its glyph, its title and its action over the body. `header="tinted"` is the legacy
 * `SectionCard` of Projects and Tasks (a tinted band and a glyph tile); the plain one is the card of
 * the Settings pages. `icon` takes a Lucide name (`Folder`) or a Settings mark (`folder`). The header
 * keeps the title at least 9rem wide and wraps the action under it when the card is narrower, so a
 * narrow centre cuts neither the title nor the action.
 */
export function SectionCard(props: {
  title: string;
  icon?: IconName | MarkName;
  tone?: GlyphTone;
  /** A sentence the title cannot carry, behind the info glyph. */
  info?: string;
  /** What the header shows after the title: a badge, a count, a button. */
  action?: JSX.Element;
  label?: string;
  class?: string;
  /** The tinted header of the projected cards; the plain one of Settings without it. */
  header?: "plain" | "tinted";
  /** Nested inside another card: no second border, only the recessed fill. */
  inset?: boolean;
  children?: JSX.Element;
}) {
  const tinted = (): boolean => props.header === "tinted";
  const icon = (): IconName | undefined => (props.icon === undefined ? undefined : iconName(props.icon));
  return (
    <View
      accessibilityLabel={props.label ?? (tinted() ? undefined : `card ${props.title}`)}
      class={`min-w-0 overflow-hidden ${props.inset === true ? "bg-background/40" : "border border-border/70 bg-card text-card-foreground"} ${round(props.inset === true ? "control" : "surface")} ${props.class ?? ""}`}
    >
      <View class={`flex-row flex-wrap items-center justify-between gap-2 border-b border-border/60 px-5 py-3.5 ${tinted() ? "min-h-12 bg-muted/40" : "bg-transparent"}`}>
        <View class={`min-w-[9rem] max-w-full flex-1 flex-row items-center ${tinted() ? "gap-2.5" : "gap-2"}`}>
          {icon() === undefined ? null : tinted() ? <GlyphTile name={icon()!} tone={props.tone} small /> : <Glyph name={icon()!} size={GLYPH_SIZE.nav} tone="neutral" />}
          <Tip tip={fullTip(props.title)} class="min-w-0 flex-1">
            <Text class={`min-w-0 truncate ${tinted() ? "line-clamp-1 text-base font-semibold tracking-tight" : "text-sm font-semibold"} text-foreground`}>{props.title}</Text>
          </Tip>
          <InfoHint label={props.title} text={props.info} />
        </View>
        {props.action === undefined ? null : <View class="shrink-0 flex-row items-center">{props.action}</View>}
      </View>
      {props.children}
    </View>
  );
}

/**
 * Collapsible section over native `nsh/base` Accordion primitives for advanced or secondary
 * settings blocks. Supports controlled (`open` + `onOpenChange`) and uncontrolled (`defaultOpen`) usage.
 */
export function CollapsibleSection(props: {
  title: string;
  icon?: IconName | MarkName;
  info?: string;
  badge?: JSX.Element;
  /** Nested inside another card: no second border, only the recessed fill. */
  inset?: boolean;
  defaultOpen?: boolean;
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
  label?: string;
  triggerLabel?: string;
  class?: string;
  contentClass?: string;
  children?: JSX.Element;
}) {
  const internalOpen = signal(props.defaultOpen === true);
  const isOpen = (): boolean => (props.open !== undefined ? props.open : internalOpen());
  const setOpen = (next: boolean): void => {
    if (props.open === undefined) internalOpen.set(next);
    props.onOpenChange?.(next);
  };
  const icon = (): IconName | undefined => (props.icon === undefined ? undefined : iconName(props.icon));
  const nested = (): boolean => props.inset === true;
  return (
    <View
      accessibilityLabel={props.label}
      class={`min-w-0 overflow-hidden ${nested() ? "bg-background/40" : "border border-border/70 bg-card text-card-foreground"} ${round(nested() ? "control" : "surface")} ${props.class ?? ""}`}
    >
      <Accordion
        value={isOpen() ? ["body"] : []}
        onChange={(event) => setOpen(event.value.includes("body"))}
      >
        <AccordionItem value="body">
          <AccordionHeader level={3} class={`min-w-0 flex-row items-center gap-2 ${nested() ? "pe-3" : "pe-4"}`}>
            <AccordionTrigger
              accessibilityLabel={props.triggerLabel ?? props.title}
              class={`min-w-0 flex-1 flex-row items-center gap-2 ${nested() ? "ps-3" : "ps-5"} pe-2 py-3 text-start hover:bg-accent/50 ${FOCUS} ${DISABLED}`}
            >
              <Glyph name={isOpen() ? "ChevronDown" : "ChevronRight"} size={GLYPH_SIZE.badge} tone="neutral" />
              {icon() === undefined ? null : <Glyph name={icon()!} size={GLYPH_SIZE.nav} tone="neutral" />}
              <Tip tip={fullTip(props.title)} class="min-w-0 flex-1">
                <Text class="min-w-0 truncate text-sm font-medium text-foreground">{props.title}</Text>
              </Tip>
            </AccordionTrigger>
            {props.badge === undefined ? null : <View class="min-w-0 max-w-full shrink-0 flex-row items-center">{props.badge}</View>}
            <InfoHint label={props.title} text={props.info} />
          </AccordionHeader>
          <AccordionPanel reveal accessibilityLabel={props.title}>
            <View class={props.contentClass ?? (nested() ? "border-t border-border/60 p-3" : "border-t border-border/60 p-4")}>
              {isOpen() ? props.children : null}
            </View>
          </AccordionPanel>
        </AccordionItem>
      </Accordion>
    </View>
  );
}

/**
 * A row of a card: compact inline rows (switches) let the label flow naturally with its info glyph
 * attached and pin the control to the end; field rows use a stable 16 rem label column and a
 * bounded right control column so inputs never stretch across ultrawide viewports.
 */
export function Row(props: { label: string; help?: string; children?: JSX.Element; stacked?: boolean; inline?: boolean }) {
  const stacked = (): boolean => props.stacked === true || (props.inline !== true && centerWidth() < 700);
  if (props.inline === true && props.stacked !== true) {
    return (
      <View class={`flex-row flex-wrap items-center justify-between gap-x-4 gap-y-2 border-b border-border/50 px-5 ${compact() ? "py-2" : "py-3"}`}>
        <View class="min-w-0 flex-1 flex-row items-start gap-1.5">
          <Text class="min-w-0 shrink text-sm text-foreground">{props.label}</Text>
          <InfoHint label={props.label} text={props.help} class="mt-0.5" />
        </View>
        <View class="shrink-0 flex-row items-center gap-2">{props.children}</View>
      </View>
    );
  }
  return (
    <View
      class={
        stacked()
          ? `w-full min-w-0 flex-col items-stretch gap-2 border-b border-border/50 px-5 ${compact() ? "py-2" : "py-3"}`
          : `min-w-0 flex-row flex-wrap items-center justify-between gap-x-6 gap-y-2 border-b border-border/50 px-5 ${compact() ? "py-2" : "py-3"}`
      }
    >
      <View class={stacked() ? "min-w-0 w-full gap-0.5" : "w-64 max-w-full min-w-0 shrink-0 gap-0.5"}>
        <View class="min-w-0 flex-row items-start gap-1.5">
          <Text class="min-w-0 shrink text-sm text-foreground">{props.label}</Text>
          <InfoHint label={props.label} text={props.help} class="mt-0.5" />
        </View>
      </View>
      <View class={stacked() ? "min-w-0 w-full max-w-full" : "ms-auto min-w-40 min-w-0 flex-1 max-w-md flex-row flex-wrap items-center justify-end gap-2"}>{props.children}</View>
    </View>
  );
}

/**
 * A labelled value, in the three forms the app reads one: `columns` (the Settings fact: a fixed
 * label column and a value clamped to three lines, whole in its tooltip), `compact` (a summary's
 * figure over its value) and `stacked` (a form's read-only field: the label above, with its glyph).
 */
export function Fact(props: {
  label: string;
  value: string;
  layout?: "columns" | "compact" | "stacked";
  mono?: boolean;
  icon?: IconName;
  hint?: string;
  /** Stops the stacked value at two lines, whole in its tooltip. */
  clamp?: boolean;
  testID?: string;
  /** Value alignment in the columns/compact layouts; the settings convention is end. */
  align?: "start" | "end";
}) {
  const layout = (): "columns" | "compact" | "stacked" => props.layout ?? "columns";
  const align = (): string => (props.align === "start" ? "text-start" : "text-end");
  if (layout() === "compact") {
    return (
      <View accessibilityLabel={props.testID} class="min-w-0 flex-1">
        <Text class={`line-clamp-1 w-full text-xs text-muted-foreground ${align()}`}>{props.label}</Text>
        <Text accessibilityLabel={`fact-value ${props.label}`} class={`line-clamp-1 w-full text-sm font-medium text-foreground ${align()}`}>{props.value}</Text>
        {props.hint === undefined ? null : <Text class={`line-clamp-1 w-full text-xs text-muted-foreground ${align()}`}>{props.hint}</Text>}
      </View>
    );
  }
  if (layout() === "stacked") {
    return (
      <View class="gap-1 border-b border-border py-2">
        <View class="flex-row items-center gap-1">
          {props.icon === undefined ? null : <Glyph name={props.icon} size={GLYPH_SIZE.badge} tone="neutral" />}
          <Text class="text-xs text-muted-foreground">{props.label}</Text>
        </View>
        {props.clamp === true && props.value !== "" ? (
          <View tooltip={<HintBox text={props.value} wide />}>
            <Text class="line-clamp-2 text-sm text-foreground">{props.value}</Text>
          </View>
        ) : (
          <Text class="text-sm text-foreground">{props.value}</Text>
        )}
      </View>
    );
  }
  return (
    <View
      class={`min-w-0 flex-row flex-wrap items-start gap-x-4 gap-y-1 border-b border-border/50 px-5 ${compact() ? "py-2" : "py-3.5"}`}
      accessibilityLabel={`fact ${props.label}`}
    >
      <View class="w-64 max-w-full min-w-0 shrink-0">
        <Text class="text-sm text-foreground">{props.label}</Text>
      </View>
      <View class="min-w-40 min-w-0 flex-1" tooltip={<HintBox text={props.value} wide />}>
        <Text accessibilityLabel={`fact-value ${props.label}`} class={`line-clamp-3 w-full ${align()} ${props.mono === true ? "font-mono text-xs text-foreground" : "text-sm text-foreground"}`}>{props.value}</Text>
      </View>
    </View>
  );
}

/** One line of a summary card: a quiet label and its value, end-aligned. */
export function SummaryLine(props: { label: string; value: string }) {
  return (
    <View class="min-w-0 flex-row items-baseline justify-between gap-3">
      <Text class="min-w-0 shrink text-xs text-muted-foreground">{props.label}</Text>
      <View class="min-w-0 flex-1 overflow-hidden" tooltip={<HintBox text={props.value} wide />}>
        <Text class="line-clamp-1 min-w-0 text-end text-xs text-foreground">{props.value}</Text>
      </View>
    </View>
  );
}

// ---- Stats ------------------------------------------------------------------------------------

/** A figure of a Settings page: compact label, value and optional hint. */
export function Stat(props: { label: string; value: string; hint?: string; warn?: boolean; measure?: string }) {
  const fit = scopedFit();
  return (
    <View
      class={`min-w-36 flex-1 gap-0.5 border border-border/70 bg-card px-3.5 py-2.5 ${round("card")}`}
      accessibilityLabel={`stat ${props.label}`}
      ref={props.measure === undefined ? undefined : fit(props.measure)}
      tooltip={<HintBox text={`${props.label}: ${props.value}`} wide />}
    >
      <Text class="line-clamp-1 min-w-0 text-xs text-muted-foreground">{props.label}</Text>
      <Text
        class="line-clamp-1 min-w-0 text-base font-semibold text-foreground"
        style={props.warn === true ? { color: token("warning") } : undefined}
        ref={props.measure === undefined ? undefined : fit(`${props.measure}:value`)}
      >
        {props.value}
      </Text>
      {props.hint === undefined ? null : <Text class="line-clamp-1 text-xs text-muted-foreground">{props.hint}</Text>}
    </View>
  );
}

// ---- Badges -----------------------------------------------------------------------------------

/** The five tones of the legacy `badgeVariants`. */
export type BadgeTone = "neutral" | "info" | "warn" | "ok" | "bad";

/** What a badge takes: the five, or the name a task state already carries (`success`, `warning`, ...). */
export type BadgeToneName = BadgeTone | GlyphTone;

const BADGE_BORDER: Record<BadgeTone, string> = {
  neutral: "border-border",
  info: "border-primary/30",
  warn: "border-warning/30",
  ok: "border-success/30",
  bad: "border-destructive/30",
};

const BADGE_FILL: Record<BadgeTone, string> = {
  neutral: "bg-muted",
  info: "bg-primary/10",
  warn: "bg-warning/10",
  ok: "bg-success/10",
  bad: "bg-destructive/10",
};

const BADGE_LABEL: Record<BadgeTone, string> = {
  neutral: "text-muted-foreground",
  info: "text-primary",
  warn: "text-warning",
  ok: "text-success",
  bad: "text-destructive",
};

const BADGE_GLYPH: Record<BadgeTone, GlyphTone> = {
  neutral: "neutral",
  info: "primary",
  warn: "warning",
  ok: "success",
  bad: "destructive",
};

/** The names states already carry (`primary`, `success`, ...), read as the legacy's five. */
const TONE_ALIAS: Record<string, BadgeTone> = {
  neutral: "neutral",
  info: "info",
  warn: "warn",
  ok: "ok",
  bad: "bad",
  primary: "info",
  violet: "info",
  rose: "bad",
  success: "ok",
  warning: "warn",
  destructive: "bad",
};

/** The settings status pills (`functional`, `live`, `stored`). */
export type Status = "functional" | "live" | "stored";

/**
 * The three settings pills, with the tone their meaning carries (not decoration): `functional` is a
 * state that works (`ok`), `live` says a change takes effect at once (`info`), and `stored` only that
 * the change is written (`neutral`). The words are the legacy's; the badge keeps its own size.
 */
const STATUS_STYLE: Record<"functional" | "live" | "stored", { text: string; icon: IconName; tone: BadgeTone }> = {
  functional: { text: "badgeFunctional", icon: "Check", tone: "ok" },
  live: { text: "badgeLive", icon: "Zap", tone: "info" },
  stored: { text: "badgeStored", icon: "Save", tone: "neutral" },
};

/**
 * A small tinted label: a state, an extension, a count. Its five tones are the legacy's (`neutral`,
 * `info`, `warn`, `ok`, `bad`); the names of a state's tone (`success`, `warning`, ...) are read as
 * theirs. A status (`status`) keeps the legacy pill of a Settings page, and a gap keeps its glyph.
 * One size and one shape for every badge (11 px, 500, uppercase, 4 px corners, as the legacy's).
 */
export function Badge(props: {
  text?: string;
  tone?: BadgeToneName;
  label?: string;
  icon?: IconName;
  /** The badge over a card keeps the page's background instead of a tint. */
  background?: boolean;
  /** The pill of a Settings page: what is functional, live or stored. */
  status?: Status;
  /** Long values cut with an ellipsis instead of pushing the row. */
  truncate?: boolean;
  /** A layout-test hook for the badge's own box. */
  measure?: (view: ViewRef) => void;
}) {
  const status = (): { text: string; icon: IconName; tone: BadgeTone } | undefined =>
    props.status === undefined ? undefined : STATUS_STYLE[props.status];
  const tone = (): BadgeTone => (status() === undefined ? TONE_ALIAS[props.tone ?? "neutral"] : status()!.tone);
  const icon = (): IconName | undefined => (status() === undefined ? props.icon : status()!.icon);
  const text = (): string => (status() === undefined ? (props.text ?? "") : t(status()!.text));
  const badgeClass = (): string =>
    `inline-flex w-fit shrink-0 items-center gap-1 rounded border px-1.5 py-0.5 text-xs font-medium uppercase tracking-wide ${BADGE_BORDER[tone()]} ${props.background === true ? "bg-background" : BADGE_FILL[tone()]} ${props.truncate === true ? "min-w-0 max-w-full overflow-hidden" : "whitespace-nowrap"}`;
  const content = (
    <>
      {icon() === undefined ? null : <Glyph name={icon()!} size={GLYPH_SIZE.badge} tone={BADGE_GLYPH[tone()]} />}
      <Text class={props.truncate === true ? `min-w-0 truncate ${BADGE_LABEL[tone()]}` : BADGE_LABEL[tone()]}>{text()}</Text>
    </>
  );
  return props.measure === undefined ? (
    <View accessibilityLabel={props.label} class={badgeClass()}>{content}</View>
  ) : (
    <View ref={props.measure} accessibilityLabel={props.label} class={badgeClass()}>{content}</View>
  );
}

/** The badge of a task state: its glyph and tone from the shared mapping, its name as the text. */
export function StateBadge(props: { state: string; text: string; label?: string; measure?: (view: ViewRef) => void }) {
  const mark = () => stateMark(props.state);
  return <Badge label={props.label} text={props.text} tone={mark().tone} icon={mark().icon} background measure={props.measure} />;
}

/** The badge of a goal's status, with the glyph the legacy gives it. */
export function GoalBadge(props: { status: string; text: string; label?: string }) {
  const mark = () => goalMark(props.status);
  return <Badge label={props.label} text={props.text} tone={mark().tone} icon={mark().icon} />;
}

/** A count in the header of a card or a toolbar: a glyph and a number or a few words. */
export function Count(props: { icon: IconName; text: string; tone?: GlyphTone; label?: string }) {
  return (
    <View accessibilityLabel={props.label} class={`flex-row items-center gap-1.5 border border-border bg-background px-2 py-1 ${round("control")}`}>
      <Glyph name={props.icon} size={GLYPH_SIZE.badge} tone={props.tone ?? "neutral"} />
      <Text class="text-xs text-muted-foreground">{props.text}</Text>
    </View>
  );
}

// ---- Empty, error and notice ------------------------------------------------------------------

/**
 * An empty or missing state as the legacy has it: one glyph, one short label, one recovery action;
 * what a sentence cannot carry goes behind the info glyph. The label wraps by word inside the width
 * the panel gives it: every box on the way down has `min-w-0`, so a long sentence is never wider
 * than its panel.
 */
export function EmptyState(props: {
  icon: IconName;
  text: string;
  label?: string;
  /** The recovery action the legacy offers, when there is one. */
  action?: { label: string; icon?: IconName; onPress: () => void; accessibilityLabel?: string; hint?: string };
  /** A longer explanation, shown from the info glyph. */
  help?: string;
}) {
  const track = scopedTrack();
  return (
    <View
      accessibilityLabel={props.label}
      ref={track(`dock-empty:${props.label ?? props.text}`)}
      class={`w-full min-w-0 items-center gap-3 border border-dashed border-border p-6 ${round("card")}`}
    >
      <Glyph name={props.icon} size={GLYPH_SIZE.empty} tone="neutral" />
      <View class="w-full min-w-0 flex-row items-start justify-center gap-1.5">
        <Text ref={track(`dock-empty-text:${props.label ?? props.text}`)} class="min-w-0 max-w-full shrink text-center text-sm text-muted-foreground">
          {props.text}
        </Text>
        <InfoHint label={props.text} text={props.help} class="mt-0.5" />
      </View>
      {props.action === undefined ? null : (
        <ActionButton icon={props.action.icon} label={props.action.label} accessibilityLabel={props.action.accessibilityLabel} hint={props.action.hint} onPress={props.action.onPress} />
      )}
    </View>
  );
}

/** A single-line empty or missing note under a field or inside a picker. */
export function EmptyNote(props: { text: string; detail?: string; label?: string; detailLabel?: string; padded?: boolean; class?: string }) {
  const detail = (): string => props.detail ?? "";
  return (
    <View
      accessibilityLabel={props.label}
      class={`min-w-0 ${props.padded === true ? "gap-1 px-2.5 py-3" : "gap-0.5"} ${props.class ?? ""}`}
    >
      <Text class="min-w-0 max-w-full text-xs text-muted-foreground">{props.text}</Text>
      {detail() === "" ? null : (
        <Text
          accessibilityLabel={props.detailLabel ?? (props.label === undefined ? undefined : `${props.label}-detail`)}
          class="min-w-0 max-w-full text-xs text-muted-foreground"
        >
          {detail()}
        </Text>
      )}
    </View>
  );
}

/** A readable failure: the destructive glyph and the sentence, bordered, never only a colour. */
export function ErrorBanner(props: { text: string; label?: string; compact?: boolean }) {
  return (
    <View
      role="alert"
      accessibilityLabel={props.label}
      class={`flex-row items-center gap-2 border border-destructive ${props.compact === true ? "px-2 py-1" : "px-3 py-2"} ${round("control")}`}
    >
      <Glyph name="TriangleAlert" size={GLYPH_SIZE.action} tone="destructive" />
      <Text class="min-w-0 flex-1 text-sm text-destructive">{props.text}</Text>
    </View>
  );
}

/** The shell's readable error, at the top of the form where it cannot scroll out of sight. */
export function FormError() {
  return (
    <View>
      {formError() === null ? null : <ErrorBanner label="form-error" compact text={formError()?.message ?? ""} />}
    </View>
  );
}

// ---- Toned surfaces ---------------------------------------------------------------------------

const TONE_TOKEN: Record<"warning" | "destructive" | "success" | "info", ColorToken> = {
  warning: "warning",
  destructive: "destructive",
  success: "success",
  info: "primary",
};

/**
 * A toned surface for a state that must be seen (the legacy `TonePanel`): a deep gradient from the
 * tone into the card, the tone on the glyph and the frame, never on the body text.
 */
export function TonePanel(props: {
  tone?: "warning" | "destructive" | "success" | "info";
  icon?: IconName;
  title?: string;
  action?: JSX.Element;
  label?: string;
  children?: JSX.Element;
}) {
  const color = (): string => token(TONE_TOKEN[props.tone ?? "warning"]);
  return (
    <View
      accessibilityLabel={props.label}
      class="relative overflow-hidden border p-3"
      style={{
        borderRadius: corner("surface"),
        borderColor: `color-mix(in srgb, ${color()} 45%, ${token("border")})`,
        backgroundImage: `linear-gradient(135deg, color-mix(in srgb, ${color()} 10%, ${token("card")}) 0%, ${token("card")} 58%, ${token("card")} 100%)`,
        boxShadow: `0 14px 34px -18px rgba(0, 0, 0, .7), inset 0 1px 0 color-mix(in srgb, ${color()} 22%, transparent)`,
      }}
    >
      <View class="flex-row items-start gap-3">
        {props.icon === undefined ? null : (
          <View
            class={`size-8 shrink-0 items-center justify-center ${round("card")}`}
            style={{ backgroundColor: `color-mix(in srgb, ${color()} 18%, ${token("card")})`, boxShadow: `inset 0 0 0 1px color-mix(in srgb, ${color()} 35%, transparent)` }}
          >
            <Glyph name={props.icon} size={GLYPH_SIZE.card} tint={color()} />
          </View>
        )}
        <View class="min-w-0 flex-1 gap-1">
          {props.title === undefined ? null : <Text class="min-h-8 text-sm font-medium text-foreground">{props.title}</Text>}
          {props.children === undefined ? null : <View class="text-xs leading-snug text-muted-foreground">{props.children}</View>}
        </View>
        {props.action === undefined ? null : <View class="min-h-8 shrink-0 items-center">{props.action}</View>}
      </View>
    </View>
  );
}

// ---- Small text -------------------------------------------------------------------------------

/** A caption above a group (`data-xs` of the legacy). */
export function Kicker(props: { text: string }) {
  return <Text class="text-xs text-muted-foreground">{props.text}</Text>;
}

/** A plain note under a card or in the page. */
export function Note(props: { text: string; tone?: "muted" | "warning" }) {
  return (
    <Text class="px-1 text-xs" style={{ color: props.tone === "warning" ? token("warning") : undefined }}>
      {props.text}
    </Text>
  );
}

/** One figure of a panel: a small label over its value, in the panel's card. */
export function Metric(props: { label: string; children: JSX.Element; testId?: string }) {
  return (
    <View accessibilityLabel={props.testId} class={`min-w-0 flex-1 gap-1 ${card()}`} style={{ minWidth: 120 }}>
      <Text class="line-clamp-1 text-xs text-muted-foreground">{props.label}</Text>
      {props.children}
    </View>
  );
}
