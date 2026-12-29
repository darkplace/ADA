// The app's one kit of controls: the buttons, the hints and their tooltip, the section marks, the
// keycaps, the measurement hooks the layout tests read, and the class constants every form shares.
// A pattern lives here or nowhere.
//
// Native pieces (nsh/base): Button, Toolbar, ToolbarGroup, ToolbarSeparator, Tooltip.
// What the catalogue does not have (a card, a badge, a row, a fact, an empty state) is composed in
// `surfaces.tsx` with `View` / `Text`. Radii come from the Card corners setting (`corner`/`round`),
// never from a Tailwind size; and a tooltip goes on a `View` (`Tip`): `nsh/base`'s Button drops it.
import { cleanup, Text, View, type JSX, type ViewRef } from "nsh";
import {
  type Align,
  Button,
  type Placement,
  Toolbar,
  ToolbarGroup,
  ToolbarSeparator,
  Tooltip,
} from "nsh/base";
import { GLYPH_SIZE, Glyph, type ColorToken, type GlyphTone } from "../glyph";
import type { IconName } from "../icons";
import { animated, saving, settings, t } from "../store";

// ---- Corners and shared classes ----------------------------------------------------------------

export { type Corner, corner, round } from "./corner";
import { round } from "./corner";

// ---- Shared classes ---------------------------------------------------------------------------

/** The focus ring of a field, in the ring token. */
export const FOCUS = "focus:border-ring focus:ring-2 focus:ring-ring/30";
/**
 * The centre width under which a page's top row puts its action on a row of its own: the title row
 * and a labelled action stop sharing it (the title would be painted under the button), and the
 * Settings nav becomes the legacy picker so its pane keeps the room the cards need.
 */
export const HEADER_STACK_BELOW = 480;
/** What a control that cannot be pressed says: dimmed, never gone. */
export const DISABLED = "disabled:opacity-50";

/** The outline button of the legacy `Button variant="outline"`, at its two heights. */
export const buttonOutline = (): string => `inline-flex flex-row h-9 items-center justify-center gap-1.5 border border-border bg-transparent px-3.5 text-sm font-medium hover:bg-accent active:bg-accent/80 disabled:hover:bg-transparent ${round("control")}`;
export const buttonOutlineSmall = (): string => `inline-flex flex-row h-8 items-center justify-center gap-1.5 border border-border bg-transparent px-3 text-sm font-medium hover:bg-accent active:bg-accent/80 disabled:hover:bg-transparent ${round("control")}`;
/** The filled button of a primary action, at its two heights. */
export const buttonFilled = (): string => `inline-flex flex-row h-9 items-center justify-center gap-1.5 bg-primary px-3.5 text-sm font-medium text-primary-foreground hover:bg-primary/90 active:opacity-90 disabled:hover:bg-primary ${round("control")}`;
export const buttonFilledSmall = (): string => `inline-flex flex-row h-8 items-center justify-center gap-1.5 bg-primary px-3 text-sm font-medium text-primary-foreground hover:bg-primary/90 active:opacity-90 disabled:hover:bg-primary ${round("control")}`;
/** The destructive action: its word and glyph in the destructive tone, its fill only on hover. */
export const buttonDestructive = (): string => `inline-flex flex-row h-9 items-center justify-center gap-1.5 px-3.5 text-sm font-medium text-destructive hover:bg-destructive/10 active:bg-destructive/15 disabled:hover:bg-transparent ${round("control")}`;
export const buttonDestructiveSmall = (): string => `inline-flex flex-row h-8 items-center justify-center gap-1.5 px-3 text-sm font-medium text-destructive hover:bg-destructive/10 active:bg-destructive/15 disabled:hover:bg-transparent ${round("control")}`;
/** The bare trigger of a popup (the composer's pickers, a menu): its glyph and its word, no frame. */
export const buttonTrigger = (): string => `inline-flex flex-row h-8 items-center gap-1 px-2 hover:bg-accent active:bg-accent/80 disabled:hover:bg-transparent ${round("control")}`;

// ---- Measurement ------------------------------------------------------------------------------

/** The views a layout test measures by name (`sidebar:name:<id>`, `general:theme`, ...); filled by `ref`. */
export const fitViews: Record<string, ViewRef> = {};

/** A `ref` that records its view under `key`. */
export const fit = (key: string) => (view: ViewRef) => {
  fitViews[key] = view;
};

/** The views the settings and panel tests measure (`models:catalog`, `sessions:cell:<id>:<column>`, ...). */
export const settingsViews: Record<string, ViewRef> = {};

/** A `ref` that records its view under `key` for the settings and panel tests. */
export const track = (key: string) => (view: ViewRef) => {
  settingsViews[key] = view;
};

/**
 * A component-scoped measurement recorder: the refs it returns write into `views`, and every key
 * they wrote is dropped when the component that called it unmounts. Call it at the top of the
 * component that owns the measured views, never inside a ref callback. An entry another live
 * view already replaced is left alone.
 */
export function measureViews(views: Record<string, ViewRef>): (key: string) => (view: ViewRef) => void {
  const owned = new Map<string, ViewRef>();
  cleanup(() => {
    for (const [key, view] of owned) {
      if (views[key] === view) delete views[key];
    }
    owned.clear();
  });
  return (key: string) => (view: ViewRef) => {
    owned.set(key, view);
    views[key] = view;
  };
}

/** `fit` scoped to the calling component: its `fitViews` entries go away when it unmounts. */
export const scopedFit = (): ((key: string) => (view: ViewRef) => void) => measureViews(fitViews);

/** `track` scoped to the calling component: its `settingsViews` entries go away when it unmounts. */
export const scopedTrack = (): ((key: string) => (view: ViewRef) => void) => measureViews(settingsViews);

// ---- Text form of a tooltip -------------------------------------------------------------------

/**
 * The one tooltip bubble over native `nsh/base` `Tooltip`. `wide` holds a full name or path;
 * the narrow one a word or a sentence.
 */
export function HintBox(props: {
  text: string;
  wide?: boolean;
  placement?: Placement;
  align?: Align;
  offset?: number;
  delay?: number;
}) {
  return (
    <Tooltip
      placement={props.placement ?? "top"}
      align={props.align ?? "center"}
      offset={props.offset ?? 4}
      delay={props.delay ?? 500}
      class={`${props.wide === true ? "max-w-96" : "max-w-80"} border border-border bg-popover px-2 py-1 shadow-md ${round("control")} ${animated() ? "transition-opacity duration-150" : ""}`}
      startingClass={animated() ? "opacity-0" : undefined}
      endingClass={animated() ? "opacity-0" : undefined}
    >
      <Text class="text-xs text-popover-foreground">{props.text}</Text>
    </Tooltip>
  );
}

/** The tooltip that gives a cut text whole: a name, a title, a value the cell could not hold. */
export const fullTip = (text: string): JSX.Element => <HintBox text={text} wide />;

/**
 * A hint on a control the catalogue draws itself. `nsh/base`'s `Button` takes a `tooltip` prop and
 * drops it, so the hint goes on a `View` around the control, which presents a native `Tooltip`.
 * The wrapper keeps the control's place in its row (`class`) and is no press target of its own.
 * When no tip and no wrapper class are provided, return children directly so nothing wraps the
 * press target.
 */
export function Tip(props: {
  tip?: JSX.Element;
  text?: string;
  wide?: boolean;
  placement?: Placement;
  align?: Align;
  offset?: number;
  delay?: number;
  class?: string;
  children?: JSX.Element;
}) {
  const bubble = (): JSX.Element | undefined =>
    props.tip ??
    (props.text !== undefined && props.text !== "" ? (
      <HintBox
        text={props.text}
        wide={props.wide}
        placement={props.placement}
        align={props.align}
        offset={props.offset}
        delay={props.delay}
      />
    ) : undefined);
  if (bubble() === undefined && props.class === undefined) {
    return <>{props.children}</>;
  }
  return (
    <View tooltip={bubble()} class={props.class ?? "shrink-0 items-center"}>
      {props.children}
    </View>
  );
}

/** A small `i` control whose explanation lives in its native `Tooltip`, not in the page. */
export function InfoHint(props: { label: string; text?: string; placement?: Placement; class?: string }) {
  if (props.text === undefined || props.text === "") return null;
  return (
    <View
      focusable
      hitSlop={4}
      tooltip={<HintBox text={props.text} placement={props.placement} />}
      accessibilityLabel={`${t("tui.layer.help")}: ${props.label}`}
      class={`size-4 shrink-0 items-center justify-center rounded-full border border-border hover:bg-accent ${FOCUS} ${animated() ? "transition-colors" : ""} ${props.class ?? ""}`}
    >
      <Text class="text-xs font-semibold text-muted-foreground">i</Text>
    </View>
  );
}

// ---- Section marks ----------------------------------------------------------------------------

/** The Settings marks, each one a Lucide icon of the shared catalogue (`icons.ts`). */
const MARKS = {
  settings: "Settings",
  palette: "Palette",
  message: "MessageSquare",
  bell: "Bell",
  command: "Command",
  wallet: "Wallet",
  info: "Info",
  bug: "Bug",
  folder: "FolderKanban",
  history: "History",
  network: "Network",
  cpu: "Cpu",
  bot: "Bot",
  hammer: "Hammer",
  plug: "Plug",
  boxes: "Boxes",
  puzzle: "Puzzle",
  book: "BookOpen",
  webhook: "Webhook",
  panel: "PanelTop",
  cloud: "Cloud",
  shield: "Shield",
  check: "Check",
  loader: "Loader2",
} as const satisfies Record<string, IconName>;

export type MarkName = keyof typeof MARKS;

/** A Settings mark name, or the Lucide name a projected card passes: one icon, one resolution. */
export const iconName = (name: IconName | MarkName): IconName => (name in MARKS ? MARKS[name as MarkName] : (name as IconName));

/** One of the section marks, in the tone its section carries (`primary`, `violet`, `success`,
 * `warning`, `rose`), the current one always primary. */
export function Icon(props: { name: MarkName; size?: number; active?: boolean; tone?: GlyphTone }) {
  const tone = (): GlyphTone => (props.active === true ? "primary" : (props.tone ?? "neutral"));
  return <Glyph name={MARKS[props.name]} size={props.size ?? GLYPH_SIZE.card} tone={tone()} />;
}

// ---- Buttons ----------------------------------------------------------------------------------

/** A glyph button with its accessible label and a tooltip that says the same in words. */
export function IconButton(props: {
  icon: IconName;
  /** The accessibility label (the test-facing name, like every other control of the app). */
  label: string;
  /** What the tooltip says, in words. */
  hint: string;
  onPress: () => void;
  disabled?: boolean;
  color?: ColorToken;
  /** The glyph's tone, over `color`: the state the action is in (a pinned task, a live switch). */
  tone?: GlyphTone;
  size?: number;
  /** Gives the keyboard focus to it (a dialog's first stop). */
  ref?: (node: ViewRef) => void;
  /** Replaces the default square size (`size-7`/`size-9`) when a toolbar row needs another step. */
  boxClass?: string;
}) {
  return (
    <Tip tip={<HintBox text={props.hint} />}>
      <Button
        ref={props.ref}
        accessibilityLabel={props.label}
        disabled={props.disabled}
        onPress={props.onPress}
        class={`inline-flex flex-row min-h-0 items-center justify-center gap-1.5 text-sm font-medium hover:bg-accent active:bg-accent/80 disabled:hover:bg-transparent ${animated() ? "transition-colors" : ""} ${FOCUS} ${DISABLED} ${props.boxClass ?? (props.size !== undefined && props.size <= GLYPH_SIZE.action ? "size-7" : "size-9")} ${round("control")}`}
      >
        <Glyph name={props.icon} size={props.size ?? GLYPH_SIZE.card} color={props.color ?? "foreground"} tone={props.tone} />
      </Button>
    </Tip>
  );
}

/**
 * A button with its glyph and its word, as the legacy `Button` with an icon: the action keeps its
 * label for the person and for tests, and the glyph says it at a glance. `primary` fills it;
 * `destructive` paints it in the error tone. `ref` gives the keyboard focus to it (a dialog's safe
 * action).
 */
export function ActionButton(props: {
  icon?: IconName;
  label: string;
  onPress: () => void;
  /** What a screen reader and a test call it, when it is not the visible label. */
  accessibilityLabel?: string;
  primary?: boolean;
  disabled?: boolean;
  destructive?: boolean;
  /** The tooltip, for a button whose label is a short word. */
  hint?: string;
  small?: boolean;
  ref?: (node: ViewRef) => void;
}) {
  const filled = (): boolean => props.primary === true;
  const small = (): boolean => props.small === true;
  const frame = (): string =>
    filled()
      ? small()
        ? buttonFilledSmall()
        : buttonFilled()
      : props.destructive === true
        ? small()
          ? buttonDestructiveSmall()
          : buttonDestructive()
        : small()
          ? buttonOutlineSmall()
          : buttonOutline();
  return (
    <Tip tip={props.hint === undefined ? undefined : <HintBox text={props.hint} />}>
      <Button
        ref={props.ref}
        accessibilityLabel={props.accessibilityLabel ?? props.label}
        disabled={props.disabled}
        onPress={props.onPress}
        class={`${frame()} ${animated() ? "transition-colors" : ""} ${FOCUS} ${DISABLED}`}
      >
        {props.icon === undefined ? null : (
          <Glyph
            name={props.icon}
            size={GLYPH_SIZE.section}
            color={filled() ? "primary-foreground" : props.destructive === true ? "destructive" : "foreground"}
          />
        )}
        <Text class={filled() ? "text-sm font-medium text-primary-foreground" : props.destructive === true ? "text-sm font-medium text-destructive" : "text-sm font-medium text-foreground"}>
          {props.label}
        </Text>
      </Button>
    </Tip>
  );
}

/** Save and Cancel of a form. */
export function FormActions(props: { onSave: () => void; onCancel: () => void }) {
  return (
    <View class="gap-2">
      <View class="flex-row gap-2">
        <ActionButton icon="Save" label={saving() ? t("settings.saving") : t("common.save")} accessibilityLabel={t("common.save")} primary disabled={saving()} onPress={props.onSave} />
        <ActionButton icon="X" label={t("common.cancel")} onPress={props.onCancel} />
      </View>
    </View>
  );
}

/** Native toolbar wrapper over `nsh/base` Toolbar with keyboard arrow navigation. */
export function ActionToolbar(props: {
  axis?: "horizontal" | "vertical";
  disabled?: boolean;
  accessibilityLabel?: string;
  class?: string;
  children?: JSX.Element;
}) {
  const axis = (): "horizontal" | "vertical" => props.axis ?? "horizontal";
  return (
    <Toolbar
      axis={axis()}
      disabled={props.disabled}
      accessibilityLabel={props.accessibilityLabel}
      class={props.class ?? (axis() === "vertical" ? "inline-flex flex-col items-stretch gap-1" : "inline-flex flex-row items-center gap-1")}
    >
      {props.children}
    </Toolbar>
  );
}

/** Related controls inside an `ActionToolbar`. */
export function ActionToolbarGroup(props: {
  disabled?: boolean;
  accessibilityLabel?: string;
  class?: string;
  children?: JSX.Element;
}) {
  return (
    <ToolbarGroup
      disabled={props.disabled}
      accessibilityLabel={props.accessibilityLabel}
      class={props.class ?? "inline-flex flex-row items-center gap-1"}
    >
      {props.children}
    </ToolbarGroup>
  );
}

/** Hairline separator between groups inside an `ActionToolbar`. */
export function ActionToolbarSeparator(props: { class?: string }) {
  return <ToolbarSeparator class={props.class ?? "mx-1.5 h-4 w-px shrink-0 bg-border/80"} />;
}

// ---- Sections and keys ------------------------------------------------------------------------

/** A titled block of a data panel: its glyph, its name. */
export function Section(props: { icon: IconName; text: string; hint?: string; tone?: GlyphTone; size?: number }) {
  return (
    <View class="min-w-0 flex-row items-center gap-1.5">
      <Glyph name={props.icon} size={props.size ?? GLYPH_SIZE.badge} tone={props.tone ?? "neutral"} />
      <Text class="min-w-0 shrink text-xs font-semibold uppercase tracking-wide text-muted-foreground">{props.text}</Text>
      {props.hint === undefined ? null : <InfoHint label={props.text} text={props.hint} />}
    </View>
  );
}

/**
 * A keycap: one shortcut, as the legacy "Keyboard keys" row writes it. It is as wide as its keys:
 * inside a stacked row (a centre under 700) it used to stretch to the whole control's width.
 */
export function Kbd(props: { keys: string }) {
  return (
    <View class={`shrink-0 self-start border border-border bg-background px-2 py-0.5 ${round("chip")}`}>
      <Text class="font-mono text-xs text-foreground">{props.keys}</Text>
    </View>
  );
}

// ---- Text -------------------------------------------------------------------------------------

/** `{name}` placeholders of a translated string, replaced by hand: the dictionary has no interpolation. */
export function fmt(text: string, vars: Record<string, string | number>): string {
  return text.replace(/\{(\w+)\}/g, (_, name: string) => String(vars[name] ?? `{${name}}`));
}

/** The same replacement under the name the panels were written with. */
export const fill = fmt;

/** A text cut to `max` characters, with an ellipsis. */
export const clip = (value: string, max: number): string => (value.length > max ? `${value.slice(0, max)}…` : value);
