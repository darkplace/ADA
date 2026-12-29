import { Canvas, Path2D, View, token, type Tokens } from "nsh";
import { animated } from "./store";
import { round } from "./ui/corner";
import { ICONS, type IconName } from "./icons";

/** The colour tokens: every token but the corner radius. */
export type ColorToken = Exclude<keyof Tokens, "radius" | "font-sans" | "font-mono">;

/**
 * The tones a glyph can carry, as the legacy `GlyphTone` plus the neutral one: `primary` for the
 * current or live, `success` for done and ready, `warning` for waiting and attention, `violet` for
 * the specialist and generation tools, `rose` for the plugin sections (the legacy's name for the
 * destructive token), `destructive` for errors and `neutral` for the rest.
 */
export type GlyphTone = "primary" | "success" | "warning" | "violet" | "rose" | "destructive" | "neutral";

interface ToneColor {
  /** The theme token, when the tone has one. */
  token?: ColorToken;
  /** The classes of a tinted square in this tone (20% fill, 30% edge), when a token carries it. */
  tile?: string;
  /** The class of the soft fill of a selected rail mark (16%), when a token carries it. */
  fill?: string;
}

const NEUTRAL_COLOR = "muted-foreground" satisfies ColorToken;

const TONES: Record<GlyphTone, ToneColor> = {
  primary: { token: "primary", tile: "border-primary/30 bg-primary/20", fill: "bg-primary/15" },
  success: { token: "success", tile: "border-success/30 bg-success/20", fill: "bg-success/15" },
  warning: { token: "warning", tile: "border-warning/30 bg-warning/20", fill: "bg-warning/15" },
  violet: { token: "chart-3", tile: "border-chart-3/30 bg-chart-3/20", fill: "bg-chart-3/15" },
  // The legacy `GLYPH_COLOR.rose` is the destructive token under the name the plugin sections use.
  rose: { token: "destructive", tile: "border-destructive/30 bg-destructive/20", fill: "bg-destructive/15" },
  destructive: { token: "destructive", tile: "border-destructive/30 bg-destructive/20", fill: "bg-destructive/15" },
  neutral: { token: NEUTRAL_COLOR, tile: "border-border bg-muted", fill: "bg-muted" },
};

/** The glyph sizes of the legacy by context; every surface takes its size from here. */
export const GLYPH_SIZE = {
  /** A pin, an archive or a lock beside a row's name (`size={10}`). */
  mark: 10,
  /** A state glyph and the glyph in a badge or a stat line (`size-3`). */
  badge: 12,
  /** A section header of the sidebar and a small action (`size={13}`). */
  section: 13,
  /** An icon button and a menu action (`size={14}`). */
  action: 14,
  /** A provider or model logo beside a name (`size={18}`). */
  logo: 18,
  /** A navigation row, the sidebar's buttons and a card header (`size={15}`). */
  nav: 15,
  /** A screen header's own action and a card tile (`size={16}`). */
  card: 16,
  /** A dock rail mark (`size={19}`). */
  rail: 19,
  /** An empty state (`size={26}`). */
  empty: 26,
} as const;

const paths = new Map<IconName, Path2D[]>();

function shapes(name: IconName): Path2D[] {
  let cached = paths.get(name);
  if (cached === undefined) {
    cached = ICONS[name].map((d) => new Path2D(d));
    paths.set(name, cached);
  }
  return cached;
}

/** The colour a tone draws in, as a CSS colour. */
export function toneStroke(tone: GlyphTone): string {
  const found = TONES[tone];
  return token(found.token ?? NEUTRAL_COLOR);
}

/**
 * A Lucide icon: its 24x24 outline stroked on a canvas in a tone, a theme token (or an explicit `tint`),
 * so it follows the theme and the colour of the state it marks. Decorative: the control around it
 * carries the accessible name.
 */
export function Glyph(props: { name: IconName; size?: number; color?: ColorToken; tint?: string; tone?: GlyphTone }) {
  const size = props.size ?? 18;
  const spinning = () => props.name === "Loader2";
  return (
    <Canvas
      accessibilityElementsHidden
      testID={`icon ${props.name}`}
      style={{
        width: size,
        height: size,
        ...(spinning()
          ? {
              animationName: animated() ? "spin" : undefined,
              animationDuration: animated() ? "900ms" : undefined,
              animationTimingFunction: "linear",
              animationIterationCount: "infinite",
              animationFrameRate: 30,
            }
          : {}),
      }}
      draw={(cx) => {
        cx.strokeStyle =
          props.tone !== undefined ? toneStroke(props.tone) : (props.tint ?? token(props.color ?? "foreground"));
        cx.lineWidth = 2;
        cx.lineCap = "round";
        cx.lineJoin = "round";
        cx.scale(size / 24, size / 24);
        for (const path of shapes(props.name)) cx.stroke(path);
      }}
    />
  );
}

/** The theme colour mixed into the soft fill behind a selected dock mark. */
export function toneFill(tone: GlyphTone): { class: string; style?: { backgroundColor: string } } {
  return { class: "", style: { backgroundColor: `color-mix(in srgb, ${toneStroke(tone)} 16%, transparent)` } };
}

/**
 * The legacy glyph chip: one small tinted square around an icon, the mark a card, a row or a panel
 * header carries (30px with a 16px icon; `small`: 24px with a 14px icon).
 */
export function GlyphTile(props: { name: IconName; tone?: GlyphTone; small?: boolean; label?: string }) {
  // Read inside the JSX: a tile's props follow the state it marks.
  const tone = (): GlyphTone => props.tone ?? "primary";
  const small = () => props.small === true;
  return (
    <View
      accessibilityLabel={props.label}
      class={`shrink-0 items-center justify-center border ${small() ? "size-6" : "size-[30px]"} ${round("control")} ${TONES[tone()].tile ?? ""}`}
    >
      <Glyph name={props.name} size={small() ? 14 : 16} tone={tone()} />
    </View>
  );
}

// ---- Task and step states ---------------------------------------------------------------------

/** A task state's mark in a row (the sidebar: a failure is a cross) or in a badge (a failure is a triangle). */
export type StateContext = "row" | "badge";

interface StateMarkDef {
  icon: IconName;
  tone: GlyphTone;
}

const STATE_MARKS: Record<string, StateMarkDef> = {
  running: { icon: "Loader2", tone: "primary" },
  pending: { icon: "Loader2", tone: "primary" },
  waiting: { icon: "Clock", tone: "warning" },
  "awaiting-user": { icon: "MessageCircle", tone: "success" },
  done: { icon: "Check", tone: "success" },
  failed: { icon: "TriangleAlert", tone: "destructive" },
  interrupted: { icon: "TriangleAlert", tone: "destructive" },
  stopped: { icon: "Pause", tone: "warning" },
  cancelled: { icon: "CircleSlash", tone: "destructive" },
  refused: { icon: "CircleSlash", tone: "warning" },
};

const NEUTRAL_STATE: StateMarkDef = { icon: "Circle", tone: "neutral" };

/** The glyph and tone of a task state, as the legacy `StateGlyph` and `STATE_TONE` give them. */
export function stateMark(state: string, context: StateContext = "badge"): StateMarkDef {
  const found = STATE_MARKS[state] ?? NEUTRAL_STATE;
  return context === "row" && found.icon === "TriangleAlert" ? { icon: "X", tone: found.tone } : found;
}

/** The tone of a task state, for its badge and its text. */
export const stateTone = (state: string): GlyphTone => stateMark(state).tone;

/** The glyph of a task state. */
export function StateGlyph(props: { state: string; size?: number; context?: StateContext }) {
  const mark = () => stateMark(props.state, props.context);
  return <Glyph name={mark().icon} size={props.size ?? GLYPH_SIZE.badge} tone={mark().tone} />;
}

/** A goal status's glyph and tone (`active`, `paused`, `blocked`, `budgetLimited`, `complete`). */
const GOAL_MARKS: Record<string, StateMarkDef> = {
  active: { icon: "Target", tone: "primary" },
  paused: { icon: "Pause", tone: "warning" },
  blocked: { icon: "CircleSlash", tone: "destructive" },
  budgetLimited: { icon: "Gauge", tone: "warning" },
  complete: { icon: "Check", tone: "success" },
};

export function goalMark(status: string): StateMarkDef {
  return GOAL_MARKS[status] ?? NEUTRAL_STATE;
}

// ---- Dock panels ------------------------------------------------------------------------------

/** The tone of each dock panel's rail mark and header chip, as the legacy `PANELS` registry. */
export const PANEL_TONES: Record<string, GlyphTone> = {
  browser: "primary",
  terminal: "success",
  notes: "warning",
  work: "warning",
  errands: "primary",
  generate: "violet",
  render: "violet",
  game: "violet",
  sculta: "violet",
  builder: "primary",
  viewer: "primary",
  "task-plan": "primary",
  "task-delegations": "violet",
  "task-quality": "primary",
  "task-recap": "success",
  "task-log": "warning",
  usage: "success",
  system: "primary",
  "needs-you": "warning",
};

/** A panel's tone; a plugin's panel is violet, as the legacy default. */
export const panelTone = (id: string): GlyphTone => PANEL_TONES[id] ?? "violet";
