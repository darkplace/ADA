import type { IconName } from "./icons";

export const ASSET_CATEGORY_IDS = [
  "ui",
  "characters",
  "objects",
  "3d",
  "environment",
  "effects",
  "edit",
  "motion",
  "audio",
] as const;

export type AssetCategoryId = (typeof ASSET_CATEGORY_IDS)[number];
export type AssetKind = "image" | "video" | "audio" | "model";

export interface AssetPreset {
  id: string;
  family: string;
  workflow: string;
  needsSource: boolean;
  label?: string;
  slice?: boolean;
  tile?: boolean;
  examples?: string[];
  template: string;
}

export interface AssetType {
  id: string;
  category: AssetCategoryId;
  kind: AssetKind;
  presetId?: string;
  workflow?: string;
  labelKey: string;
  needsSource?: boolean;
  slice?: boolean;
  tile?: boolean;
}

export interface AssetCategory {
  id: AssetCategoryId;
  icon: IconName;
  labelKey: string;
  hintKey: string;
  types: AssetType[];
}

export const DEFAULT_ASSET_STYLE =
  "clean shapes, clear silhouette, limited palette, soft even light, no text";

export const ASSET_PRESETS: readonly AssetPreset[] = [
  {
    id: "character-sprite",
    family: "creature",
    workflow: "comfy-sprite-128",
    needsSource: false,
    template:
      "{subject}, full-body character sprite, side view, centered, feet on the same baseline, game asset",
  },
  {
    id: "character-sprite-hd",
    family: "creature",
    workflow: "comfy-sprite-512",
    needsSource: false,
    template:
      "{subject}, full-body character reference sprite, side view, centered, feet on the same baseline, game asset",
  },
  {
    id: "character-turnaround",
    family: "creature",
    workflow: "comfy-turnaround-qwen",
    needsSource: true,
    template: "{subject}",
  },
  {
    id: "character-walk",
    family: "creature",
    workflow: "comfy-walk-ref",
    needsSource: true,
    template: "{subject}",
  },
  {
    id: "prop-sprite",
    family: "object",
    workflow: "comfy-sprite-128",
    needsSource: false,
    template: "{subject}, game prop, three-quarter view, clean silhouette, readable at small size",
  },
  {
    id: "object-sheet",
    family: "object",
    workflow: "comfy-sheet-object",
    needsSource: true,
    template: "{subject}",
  },
  {
    id: "icon",
    family: "icons",
    workflow: "comfy-icon-64",
    needsSource: false,
    template: "{subject}",
  },
  {
    id: "tile",
    family: "terrain",
    workflow: "comfy-tile-512",
    needsSource: false,
    tile: true,
    template: "{subject}",
  },
  {
    id: "ui-frame",
    family: "ui",
    workflow: "comfy-flux-frame",
    needsSource: false,
    label: "App frame (9-slice)",
    slice: true,
    examples: [
      "thin blue border, dark frosted glass, 12 px rounded corners",
      "warm brass border, charcoal leather, 8 px rounded corners",
      "4 px cream border, pixel-art notched corners, plum interior",
      "cyan rim light, glassmorphism panel, 16 px rounded corners",
    ],
    template:
      "a rounded rectangle UI panel that fills the entire square image edge to edge with no margin, {subject}, thick border, solid interior, flat front view, crisp edges, empty center, no text, no icons",
  },
  {
    id: "ui-button",
    family: "ui",
    workflow: "comfy-flux-frame",
    needsSource: false,
    label: "App button",
    slice: true,
    examples: [
      "blue primary, 10 px radius, subtle inner highlight",
      "danger red, 8 px radius, pressed state, darker edge",
      "pixel-art button, 4 px black outline, cream face, amber rim",
      "quiet ghost button, 1 px gray border, transparent center",
    ],
    template:
      "a single rounded rectangle app button that fills the entire square image edge to edge with no margin, {subject}, flat front view, crisp edges, empty center, no text, no icon",
  },
  {
    id: "app-icon",
    family: "icons",
    workflow: "comfy-flux-icon",
    needsSource: false,
    label: "App icon",
    examples: [
      "focus timer hourglass, amber accent",
      "vault shield, teal and steel",
      "podcast waveform, violet gradient",
      "leaf and sun, warm green, wellness app",
    ],
    template:
      "one app icon, {subject}, bold simple silhouette filling most of the square, flat vector, centered, no text",
  },
  {
    id: "app-icon-redmond",
    family: "icons",
    workflow: "comfy-zimage-redmond-icon",
    needsSource: false,
    label: "App icon (Redmond)",
    examples: [
      "focus timer hourglass, amber accent",
      "vault shield, teal and steel",
      "podcast waveform, violet accent",
      "leaf and sun, warm green, wellness app",
    ],
    template:
      "ICREDM, ICONS, {subject}, bold simple silhouette filling most of the square, flat vector, centered, no text",
  },
  {
    id: "logo",
    family: "icons",
    workflow: "comfy-flux-logo",
    needsSource: false,
    label: "Logo",
    examples: [
      "minimal fox mark, geometric, two colors",
      "orbit ring and dot, deep indigo",
      "mountain and wave, one continuous line",
      "paper plane, warm orange, startup mark",
    ],
    template:
      "one minimal logo mark, {subject}, flat vector, bold simple silhouette, centered, transparent background, no text",
  },
  {
    id: "ui-illustration",
    family: "ui",
    workflow: "comfy-raw-1024",
    needsSource: false,
    label: "Illustration / empty state",
    examples: [
      "empty inbox with a paper plane, muted indigo",
      "no results, a telescope and stars, deep navy",
      "first run, a small robot waving, warm gray",
      "no connection, a cut cable and clouds, slate blue",
    ],
    template: "one app illustration for an empty state, {subject}, soft shapes, limited palette, no text",
  },
  {
    id: "ui-background",
    family: "ui",
    workflow: "comfy-raw-1024",
    needsSource: false,
    label: "Background / texture",
    tile: true,
    examples: [
      "brushed dark metal, low contrast",
      "subtle dot grid on deep navy",
      "paper grain, warm off-white",
      "soft diagonal waves, graphite and indigo",
    ],
    template: "one seamless app background texture, {subject}, subtle contrast, flat view, no text",
  },
  {
    id: "ui-mockup",
    family: "ui",
    workflow: "comfy-zimage-1024",
    needsSource: false,
    label: "App screen mockup",
    examples: [
      "music player with a large cover, dark theme",
      "settings screen with grouped rows, light theme",
      "analytics dashboard with four cards",
      "onboarding screen with one illustration and two buttons",
    ],
    template:
      "a whole app screen mockup, {subject}, visible layout blocks, flat front view, no readable text",
  },
  {
    id: "vfx-sheet",
    family: "vfx",
    workflow: "comfy-raw-1024",
    needsSource: false,
    template: "a 4 by 4 VFX sprite sheet of {subject}, frames in reading order, loop, flat background, no text",
  },
  {
    id: "concept",
    family: "concept-art",
    workflow: "comfy-concept-1024",
    needsSource: false,
    template: "{subject}",
  },
  {
    id: "edit",
    family: "edit",
    workflow: "comfy-edit-qwen",
    needsSource: true,
    template:
      "Edit the source image: {subject}. Keep the pose, silhouette, palette and style; change only what the instruction asks.",
  },
  {
    id: "variant",
    family: "edit",
    workflow: "comfy-edit-qwen",
    needsSource: true,
    template:
      "A variation of the source image: {subject}. Keep the character identity, palette and style; change only the described detail.",
  },
  {
    id: "animate",
    family: "animate",
    workflow: "comfy-video-i2v",
    needsSource: true,
    template: "{subject}",
  },
  {
    id: "scene-video",
    family: "animate",
    workflow: "comfy-video-wan22",
    needsSource: false,
    template: "{subject}",
  },
];

export function presetById(id: string): AssetPreset | undefined {
  return ASSET_PRESETS.find((preset) => preset.id === id);
}

/** Compiles the preset contract and shared project style around the user's subject. */
export function assetPrompt(preset: AssetPreset, subject: string, style = DEFAULT_ASSET_STYLE): string {
  const clean = subject.trim();
  const base = preset.template.includes("{subject}")
    ? preset.template.replace("{subject}", clean)
    : `${preset.template} ${clean}`.trim();
  const contract = style.trim();
  return contract ? `${base}. Style: ${contract}.` : base;
}

const CATEGORY_ICON: Record<AssetCategoryId, IconName> = {
  ui: "LayoutTemplate",
  characters: "UserRound",
  objects: "Box",
  "3d": "Box",
  environment: "Mountain",
  effects: "Sparkles",
  edit: "PenTool",
  motion: "Clapperboard",
  audio: "Mic",
};

const TYPE_ORDER: Record<AssetCategoryId, string[]> = {
  ui: ["ui-frame", "ui-button", "app-icon", "app-icon-redmond", "logo", "icon", "ui-illustration", "ui-background", "ui-mockup"],
  characters: ["character-sprite", "character-sprite-hd", "character-turnaround", "character-walk"],
  objects: ["prop-sprite", "object-sheet"],
  "3d": ["mesh-3d"],
  environment: ["tile", "concept"],
  effects: ["vfx-sheet"],
  edit: ["edit", "variant"],
  motion: ["animate", "scene-video"],
  audio: ["speech", "music-acestep"],
};

const VIDEO_PRESETS = new Set(["animate", "scene-video"]);

function makeVisualType(category: AssetCategoryId, presetId: string): AssetType | null {
  const preset = presetById(presetId);
  if (!preset) return null;
  return {
    id: preset.id,
    category,
    kind: VIDEO_PRESETS.has(preset.id) ? "video" : "image",
    presetId: preset.id,
    labelKey: `asset.type.${preset.id}`,
    ...(preset.needsSource ? { needsSource: true } : {}),
    ...(preset.slice ? { slice: true } : {}),
    ...(preset.tile || preset.family === "terrain" ? { tile: true } : {}),
  };
}

const SPEECH_TYPE: AssetType = {
  id: "speech",
  category: "audio",
  kind: "audio",
  labelKey: "asset.type.speech",
};

const MUSIC_TYPE: AssetType = {
  id: "music-acestep",
  category: "audio",
  kind: "audio",
  workflow: "acestep-audio",
  labelKey: "examples.group.audioMusic",
};

const MESH_TYPE: AssetType = {
  id: "mesh-3d",
  category: "3d",
  kind: "model",
  workflow: "hunyuan3d-glb",
  labelKey: "asset.type.mesh-3d",
  needsSource: true,
};

export const ASSET_CATALOG: readonly AssetCategory[] = ASSET_CATEGORY_IDS.map((id) => ({
  id,
  icon: CATEGORY_ICON[id],
  labelKey: `asset.category.${id}`,
  hintKey: `asset.category.${id}Hint`,
  types:
    id === "audio"
      ? [SPEECH_TYPE, MUSIC_TYPE]
      : id === "3d"
        ? [MESH_TYPE]
        : TYPE_ORDER[id]
            .map((presetId) => makeVisualType(id, presetId))
            .filter((entry): entry is AssetType => entry !== null),
}));

export const ASSET_TYPE_ICONS: Record<string, IconName> = {
  "ui-frame": "LayoutTemplate",
  "ui-button": "Box",
  "app-icon": "Shapes",
  "app-icon-redmond": "Shapes",
  logo: "Sparkles",
  icon: "Puzzle",
  "ui-illustration": "Image",
  "ui-background": "Grid3x3",
  "ui-mockup": "LayoutTemplate",
  "character-sprite": "UserRound",
  "character-sprite-hd": "UserRound",
  "character-turnaround": "UserRound",
  "character-walk": "UserRound",
  "prop-sprite": "Box",
  "object-sheet": "Box",
  "mesh-3d": "Box",
  tile: "Grid3x3",
  concept: "Mountain",
  "vfx-sheet": "Sparkles",
  edit: "PenTool",
  variant: "Wand2",
  animate: "Film",
  "scene-video": "Clapperboard",
  speech: "Mic",
  "music-acestep": "AudioLines",
};

export function assetTypeById(id: string): AssetType | undefined {
  for (const cat of ASSET_CATALOG) {
    const match = cat.types.find((entry) => entry.id === id);
    if (match) return match;
  }
  return undefined;
}

export function assetCategoryById(id: string): AssetCategory {
  return ASSET_CATALOG.find((cat) => cat.id === id) ?? ASSET_CATALOG[0]!;
}

export function firstTypeOf(id: string): AssetType {
  return assetCategoryById(id).types[0]!;
}

export function presetOfType(type: AssetType | null | undefined): AssetPreset | undefined {
  return type?.presetId ? presetById(type.presetId) : undefined;
}

export function badgesForType(type: AssetType): string[] {
  const badges: string[] = [];
  if (type.needsSource) badges.push("asset.badge.source");
  if (type.slice) badges.push("asset.badge.slice");
  if (type.tile) badges.push("asset.badge.tile");
  if (type.kind === "video") badges.push("asset.badge.video");
  if (type.kind === "audio") badges.push("asset.badge.audio");
  if (type.kind === "model") badges.push("asset.badge.model");
  return badges;
}
