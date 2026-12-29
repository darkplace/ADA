// What Explore knows about the manifest: the sections the Electron gallery lists, the labels of
// their groups, and the media of a card. Pure data and functions; the screen is `screens/Explore.tsx`.
import { snapshot, t } from "./store";
import type { Asset } from "./types";

/** Plain local path for the example manifest, kept separate from the project library. */
export function assetPath(asset: Asset): string {
  return `${snapshot().examplesDir}/${asset.file}`;
}

/** Asset URI (`asset:/examples/<rel>`) for an example asset, or `null` when unavailable. */
export function exampleMediaUrl(asset: Asset): string | null {
  const explicit = (asset as Asset & { assetUrl?: unknown }).assetUrl;
  if (typeof explicit === "string" && explicit.startsWith("asset:/")) return explicit;
  if (!asset.file) return null;
  const relPath = asset.file
    .replace(/^\/+/, "")
    .split("/")
    .filter((segment) => segment !== "" && segment !== "." && segment !== "..")
    .join("/");
  if (relPath === "") return null;
  return `asset:/examples/${relPath}`;
}

/** The sections in the legacy order. A section the manifest adds later is listed after them. */
export const SECTIONS = ["app", "gameui", "pixel", "game3d", "web", "brand", "texture", "dataviz", "motion", "audio", "world"] as const;

/** Groups whose label is not `examples.group.<id>`: they reuse an asset type or category label. */
const GROUP_LABEL_KEYS: Record<string, string> = {
  frames: "examples.group.frames",
  buttons: "examples.group.buttons",
  "app-icons": "examples.group.appIcons",
  "ui-icons": "examples.group.uiIcons",
  logos: "examples.group.logos",
  illustrations: "asset.type.ui-illustration",
  backgrounds: "asset.type.ui-background",
  mockups: "asset.type.ui-mockup",
  screens: "examples.group.screens",
  characters: "asset.category.characters",
  enemies: "examples.group.enemies",
  props: "asset.category.objects",
  tiles: "asset.type.tile",
  hud: "examples.group.hud",
  items: "examples.group.items",
  vfx: "asset.category.effects",
  portraits: "examples.group.portraits",
  titles: "examples.group.titles",
  animation: "asset.category.motion",
  concepts: "asset.type.concept",
  meshes: "asset.type.mesh-3d",
  environments: "asset.category.environment",
  heroes: "examples.group.heroes",
  icons: "examples.group.icons",
  "image-loops": "examples.group.imageLoops",
  gifs: "examples.group.gifs",
  flythroughs: "examples.group.flythroughs",
  ambience: "examples.group.audioAmbience",
  music: "examples.group.audioMusic",
  foley: "examples.group.audioFoley",
  game: "examples.group.game",
  voice: "examples.group.audioVoice",
};

/** The translation of `key`, or `fallback` when the dictionaries have no such key. */
function label(key: string, fallback: string): string {
  const text = t(key);
  return text === key ? fallback : text;
}

const humanize = (id: string): string => id.replaceAll("-", " ").replace(/^./, (char) => char.toUpperCase());

/** The name of a group, as the legacy gallery spells it. */
export function groupLabel(id: string): string {
  if (id === "ui") return "UI";
  return label(GROUP_LABEL_KEYS[id] ?? `examples.group.${id}`, humanize(id));
}

/** The name of a section. */
export function sectionLabel(id: string): string {
  return label(`examples.section.${id}`, humanize(id));
}

/** What a section is for, under its title. */
export function sectionHint(id: string): string {
  return label(`examples.section.${id}Hint`, "");
}

/** `{name}` placeholders of a dictionary string. */
export function fill(text: string, values: Record<string, string | number>): string {
  return Object.entries(values).reduce((out, [key, value]) => out.replaceAll(`{${key}}`, String(value)), text);
}

export interface SectionEntry {
  id: string;
  total: number;
  groups: { id: string; count: number }[];
}

/** Every section with its count and its groups (in the order they first appear in the manifest). */
export function sectionTree(listed: readonly Asset[]): SectionEntry[] {
  const known: string[] = [...SECTIONS];
  const extra = [...new Set(listed.map((asset) => asset.section))].filter((id) => !known.includes(id)).sort();
  return [...known, ...extra].map((id) => {
    const counts = new Map<string, number>();
    for (const asset of listed) if (asset.section === id) counts.set(asset.group, (counts.get(asset.group) ?? 0) + 1);
    return { id, total: [...counts.values()].reduce((sum, count) => sum + count, 0), groups: [...counts].map(([group, count]) => ({ id: group, count })) };
  });
}

/** The legacy badge: motion, audio and the world flythroughs are the audiovisual pieces. */
export function isAudiovisual(asset: Asset): boolean {
  return asset.section === "audio" || asset.section === "motion" || (asset.section === "world" && asset.kind === "video");
}

const STILL = ["image", "gif"];

/**
 * Whether an example asset has a visual preview (`poster` on the manifest, or a raster/GIF file).
 * Views never pass raw disk paths to `<Image>`; `explore-thumbs.ts` fetches bytes via `ada.examples.bytes`.
 */
export function hasThumbnail(asset: Asset): boolean {
  return Boolean(asset.poster) || STILL.includes(asset.kind);
}

/** The glyph a card draws when it has no picture (or the picture failed to load). */
export function kindGlyph(kind: string): "Images" | "Film" | "AudioLines" | "Box" | "File" {
  if (kind === "image" || kind === "gif") return "Images";
  if (kind === "video") return "Film";
  if (kind === "audio") return "AudioLines";
  if (kind === "model") return "Box";
  return "File";
}

/** The narrowest a card of the grid may be, and the gap between cards. At 1280 the main column
 *  holds four cards, as the legacy grid does (`xl:grid-cols-4`), not three. */
export const CARD_MIN_WIDTH = 140;
export const CARD_GAP = 12;

/** Columns of the grid for the `width` it has: as many cards as fit at their minimum, from 1 to 5. */
export function columnsFor(width: number): number {
  // One column below two cards' minimum: a centre that narrow at 960x600 with the dock open drew two
  // 60-point columns, each unreadable, instead of a single card.
  return Math.min(5, Math.max(1, Math.floor((width + CARD_GAP) / (CARD_MIN_WIDTH + CARD_GAP))));
}

/** The pieces of `assets` split into rows of `columns`: the list only draws the rows in view. */
export function toRows<T>(assets: readonly T[], columns: number): T[][] {
  const rows: T[][] = [];
  for (let i = 0; i < assets.length; i += columns) rows.push(assets.slice(i, i + columns));
  return rows;
}
