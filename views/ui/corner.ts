// Corner tiers of the design contract: the Card corners setting (`cornerRadius`) and the steps below it.
import { settings } from "../store";

/**
 * A corner tier of the legacy (`index.css`): the Card corners setting, and 4, 6 and 8 px less below
 * it. `surface` is the setting itself, `card` what sits inside a surface, `control` a button or a
 * field, `chip` a chip of a row.
 */
export type Corner = "surface" | "card" | "control" | "chip";

/** The pixels of a corner tier, from the setting; the legacy never goes below 0. */
export function corner(tier: Corner): number {
  const stored = settings().cornerRadius;
  const base = typeof stored === "number" ? stored : 12;
  const drop = tier === "surface" ? 0 : tier === "card" ? 4 : tier === "control" ? 6 : 8;
  return Math.max(0, base - drop);
}

/** The class of a corner tier: the setting's radius, not a Tailwind size that ignores it. */
export const round = (tier: Corner): string => `rounded-[${corner(tier)}px]`;
