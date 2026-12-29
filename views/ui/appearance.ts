// Live interface size for NSH 0.9.0.
//
// Evidence from nsh-core 0.9.0 / nsh-base 0.9.0:
// - `setTheme` only replaces the design tokens (`Tokens`: colours, numbers, fonts).
//   Tailwind's `text-sm`/`text-xs`… map is fixed in the Tailwind theme
//   (`tailwind/theme.rs`: `rem = 16`, `text: xs = 0.75 * rem`, …), and classes read a
//   custom token only through `var(--name)` / `-[length:var(--name)]`; so cssVars cannot
//   rescale the existing `text-*` utilities.
// - `fontScale` is an environment accessor read by the core (`Core::set_font_scale`,
//   called only by the embedding Rust host); JS exposes no setter.
// - The runtime Tailwind theme prop (`Prop::TailwindTheme` on the root, set by nsh-js
//   `setup` from `nsh.json`) is handled by `Core::set_tailwind_theme`: it replaces the
//   theme, clears the class cache and restyles every node. Its `fontSize` entries are
//   points + an optional line-height multiple, so a scaled `fontSize` map scales every
//   text size live; `rem`/`spacing` stay untouched so the layout geometry does not move.

/** The interface sizes the legacy settings offer; 16 px is the design baseline. */
export const UI_FONT_SIZES = [14, 16, 18] as const;

/** A stored value outside the three choices falls back to the 16 px baseline. */
export function uiFontSize(size: number): number {
  return (UI_FONT_SIZES as readonly number[]).includes(size) ? size : 16;
}

/** Tailwind's default text scale in points (1rem = 16pt) and its line-height multiple. */
const TEXT_SCALE: Record<string, [number, number]> = {
  xs: [12, 1 / 0.75],
  sm: [14, 1.25 / 0.875],
  base: [16, 1.5],
  lg: [18, 1.75 / 1.125],
  xl: [20, 1.75 / 1.25],
  "2xl": [24, 2 / 1.5],
  "3xl": [30, 2.25 / 1.875],
  "4xl": [36, 2.5 / 2.25],
  "5xl": [48, 1],
  "6xl": [60, 1],
  "7xl": [72, 1],
  "8xl": [96, 1],
  "9xl": [128, 1],
};

const round2 = (value: number): number => Math.round(value * 100) / 100;

/** The Tailwind theme JSON for a stored `uiFontSize`, scaling only the text-size map. */
export function tailwindThemeForFontSize(size: number): string {
  const scale = uiFontSize(size) / 16;
  const fontSize: Record<string, [number, number]> = {};
  for (const [name, [points, lineHeight]] of Object.entries(TEXT_SCALE)) {
    // `rem` and `spacing` stay out so geometry does not move; line-height keeps its exact multiple.
    fontSize[name] = [round2(points * scale), lineHeight];
  }
  return JSON.stringify({ fontSize });
}
